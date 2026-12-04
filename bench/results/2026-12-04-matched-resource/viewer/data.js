window.litek8sBenchmarks = {
  "labels": {
    "shim": "Cluster crun-shim",
    "worker": "Cluster worker",
    "follower": "Cluster raft follower",
    "leader": "Cluster raft leader",
    "cgroup": "Cluster cgroup",
    "single-shim": "Single-node crun-shim",
    "single": "Single-node server",
    "single-cgroup": "Single-node cgroup",
    "size": "Executable size"
  },
  "releases": [
    {
      "key": "public",
      "label": "Public v0.2.26",
      "revision": "d4c8481a9f5dd483adb37564b5638974f0b67d79",
      "completed": {
        "six": 5,
        "single": 5
      },
      "target": "aarch64-unknown-linux-musl",
      "linkage": "static musl",
      "binary_sha256": "c03da0f38c9e3b6c35e39c85f3e278480851568f11d69117beb895c9a586fa8d",
      "stripped_bytes": 38225256,
      "stripped_mib": 36.454444885253906,
      "unstripped_bytes": null,
      "unstripped_mib": null,
      "archive_sha256": "dbcca28ce11e0b04ab89fdf9d759db746276c0e7faccf1703c45794c6520bcbc",
      "source": "https://github.com/jairoFernandez/litek8s/releases/tag/v0.2.26",
      "workflow": "https://github.com/jairoFernandez/litek8s/blob/d4c8481a9f5dd483adb37564b5638974f0b67d79/.github/workflows/release.yml"
    },
    {
      "key": "pre",
      "label": "Pre-Spec 12",
      "revision": "9957e58db63f89eb5461bc0b66014456870ce702",
      "completed": {
        "six": 5,
        "single": 5
      },
      "target": "aarch64-unknown-linux-musl",
      "linkage": "static musl",
      "binary_sha256": "14f99dc40fc9a97b31f6988f3dfc4992d09073485493333b6a63d88ed395970e",
      "stripped_bytes": 42885296,
      "stripped_mib": 40.89860534667969,
      "unstripped_bytes": 686697768,
      "unstripped_mib": 654.8860244750977,
      "toolchain": {
        "rustc": "rustc 1.90.0 (1159e78c4 2025-09-14)",
        "rust_host": "aarch64-unknown-linux-gnu",
        "llvm": "20.1.8",
        "musl": "1.2.4-2",
        "cc": "aarch64-linux-gnu-gcc (Ubuntu 13.3.0-6ubuntu2~24.04.1) 13.3.0"
      },
      "release_flags": [
        "--release",
        "--locked",
        "LITEK8S_RELEASE=1",
        "opt-level=3",
        "debuginfo=2",
        "-Cprofile-use=<revision-specific profile>",
        "strip --strip-all"
      ],
      "profile_sha256": "afc5678a9b7abfdad4e79860834dd04460c1134fe351643338727b8800913ad9",
      "unstripped_sha256": "0f8804c19c5ced9ec343c47c8274ea4571b015082ac2d94e2420c45c2c53c9ec",
      "profile_origin": "new six-node and single-node training"
    },
    {
      "key": "spec12",
      "label": "Spec 12",
      "revision": "5e3332fc440edd86df1f4e0ffa89d8fee2098add",
      "completed": {
        "six": 5,
        "single": 5
      },
      "target": "aarch64-unknown-linux-musl",
      "linkage": "static musl",
      "binary_sha256": "4d55b14dba6b92c16ea14d2630de01c46e8a58c4e519284f9565129450756b99",
      "stripped_bytes": 48980768,
      "stripped_mib": 46.711700439453125,
      "unstripped_bytes": 790553552,
      "unstripped_mib": 753.9306182861328,
      "toolchain": {
        "rustc": "rustc 1.90.0 (1159e78c4 2025-09-14)",
        "rust_host": "aarch64-unknown-linux-gnu",
        "llvm": "20.1.8",
        "musl": "1.2.4-2",
        "cc": "aarch64-linux-gnu-gcc (Ubuntu 13.3.0-6ubuntu2~24.04.1) 13.3.0"
      },
      "release_flags": [
        "--release",
        "--locked",
        "LITEK8S_RELEASE=1",
        "opt-level=3",
        "debuginfo=2",
        "-Cprofile-use=<revision-specific profile>",
        "strip --strip-all"
      ],
      "profile_sha256": "87b889bd743be94efc3c1a073e8b4aecad795cfbb2a32c6b1cb1a78c20cc5798",
      "unstripped_sha256": "c65ccacd68fc9315700a7b4d6142adf6e238b0720c48de2bccaa125a55a9427a",
      "profile_origin": "retained revision-specific five-role training"
    },
    {
      "key": "spec13",
      "label": "Spec 13",
      "revision": "1e80735971d5f102289ea84c32c147424a2802bb",
      "completed": {
        "six": 5,
        "single": 5
      },
      "target": "aarch64-unknown-linux-musl",
      "linkage": "static musl",
      "binary_sha256": "a2be29e68bb4d9fe9e26d06936cce0bccdf5ea061e10cf5883a2e7f3fc00c24a",
      "stripped_bytes": 50094920,
      "stripped_mib": 47.77423858642578,
      "unstripped_bytes": 805412080,
      "unstripped_mib": 768.1008148193359,
      "toolchain": {
        "rustc": "rustc 1.90.0 (1159e78c4 2025-09-14)",
        "rust_host": "aarch64-unknown-linux-gnu",
        "llvm": "20.1.8",
        "musl": "1.2.4-2",
        "cc": "aarch64-linux-gnu-gcc (Ubuntu 13.3.0-6ubuntu2~24.04.1) 13.3.0"
      },
      "release_flags": [
        "--release",
        "--locked",
        "LITEK8S_RELEASE=1",
        "opt-level=3",
        "debuginfo=2",
        "-Cprofile-use=<revision-specific profile>",
        "strip --strip-all"
      ],
      "profile_sha256": "a631f48a34be9627166681148f5d601fde021190a0d8cd1094129d79fcdafcd8",
      "unstripped_sha256": "bc963acc49b94c4a31fa61f44219648c8ed7d0782a851bdcf64a580ed4f0d25c",
      "profile_origin": "retained revision-specific five-role training"
    },
    {
      "key": "spec14",
      "label": "Spec 14",
      "revision": "bf8ac05827df3c000d6aebf3bda29e7758b7438f",
      "completed": {
        "six": 5,
        "single": 5
      },
      "target": "aarch64-unknown-linux-musl",
      "linkage": "static musl",
      "binary_sha256": "c16c99ca81c8a104929f62b05d245c57b50c6a72ae35570f3ff584f00e4b4a96",
      "stripped_bytes": 51602376,
      "stripped_mib": 49.21186065673828,
      "unstripped_bytes": 832825152,
      "unstripped_mib": 794.2439575195312,
      "toolchain": {
        "rustc": "rustc 1.90.0 (1159e78c4 2025-09-14)",
        "rust_host": "aarch64-unknown-linux-gnu",
        "llvm": "20.1.8",
        "musl": "1.2.4-2",
        "cc": "aarch64-linux-gnu-gcc (Ubuntu 13.3.0-6ubuntu2~24.04.1) 13.3.0"
      },
      "release_flags": [
        "--release",
        "--locked",
        "LITEK8S_RELEASE=1",
        "opt-level=3",
        "debuginfo=2",
        "-Cprofile-use=<revision-specific profile>",
        "strip --strip-all"
      ],
      "profile_sha256": "6a5cff9bbe91f3cc20c6a3e745af60537051c222dbc30457e778a4eb4c86d937",
      "unstripped_sha256": "1263d2fe673a9da0392541f095d2decb85e9efa51b12d7bb8d1b394700e80a4f",
      "profile_origin": "retained revision-specific five-role training"
    }
  ],
  "defaultRelease": "Spec 14",
  "planned_trials": 50,
  "completed_trials": 50,
  "failed_attempts": [],
  "summary": [
    {
      "build": "Public v0.2.26",
      "fixture": "six",
      "scenario": "shim",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 30,
      "min": 1.29296875,
      "max": 1.3046875,
      "median": 1.3046875,
      "mean": 1.3030598958333333,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.302734375,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk1-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.302734375,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk3-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.29296875,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.302734375,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.298828125,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.298828125,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.302734375,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.302734375,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.302734375,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.302734375,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.29296875,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "six",
      "scenario": "shim",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 30,
      "min": 1.29296875,
      "max": 1.3046875,
      "median": 1.3046875,
      "mean": 1.3030598958333333,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.302734375,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk1-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.302734375,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk3-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.29296875,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.302734375,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.298828125,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.298828125,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.302734375,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.302734375,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.302734375,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.302734375,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.3046875,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.29296875,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "six",
      "scenario": "shim",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 30,
      "min": 0.0,
      "max": 0.0,
      "median": 0.0,
      "mean": 0.0,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk1-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk3-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "six",
      "scenario": "shim",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 30,
      "min": 0.0,
      "max": 1.008948330456472,
      "median": 0.0,
      "mean": 0.29979161884336714,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk1-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk3-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.008948330456472,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.9940341232948356,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.9989514745595639,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.0057086102534811,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.9938584645385441,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.0031320903601846,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.9912840084711642,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.9996104947734381,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.998220968593331,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "six",
      "scenario": "worker",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 15,
      "min": 18.419921875,
      "max": 18.80859375,
      "median": 18.7734375,
      "mean": 18.715755208333334,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk4",
          "role": "worker",
          "value": 18.80078125,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk5",
          "role": "worker",
          "value": 18.80859375,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk6",
          "role": "worker",
          "value": 18.7734375,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk4",
          "role": "worker",
          "value": 18.76953125,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk5",
          "role": "worker",
          "value": 18.703125,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk6",
          "role": "worker",
          "value": 18.73828125,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk4",
          "role": "worker",
          "value": 18.80078125,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk5",
          "role": "worker",
          "value": 18.701171875,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk6",
          "role": "worker",
          "value": 18.8046875,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk4",
          "role": "worker",
          "value": 18.5859375,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk5",
          "role": "worker",
          "value": 18.419921875,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk6",
          "role": "worker",
          "value": 18.427734375,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk4",
          "role": "worker",
          "value": 18.80078125,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk5",
          "role": "worker",
          "value": 18.796875,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk6",
          "role": "worker",
          "value": 18.8046875,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "six",
      "scenario": "worker",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 15,
      "min": 18.4296875,
      "max": 18.80859375,
      "median": 18.796875,
      "mean": 18.725260416666668,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk4",
          "role": "worker",
          "value": 18.80078125,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk5",
          "role": "worker",
          "value": 18.80859375,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk6",
          "role": "worker",
          "value": 18.7734375,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk4",
          "role": "worker",
          "value": 18.80078125,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk5",
          "role": "worker",
          "value": 18.734375,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk6",
          "role": "worker",
          "value": 18.76953125,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk4",
          "role": "worker",
          "value": 18.8046875,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk5",
          "role": "worker",
          "value": 18.708984375,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk6",
          "role": "worker",
          "value": 18.8046875,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk4",
          "role": "worker",
          "value": 18.60546875,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk5",
          "role": "worker",
          "value": 18.4296875,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk6",
          "role": "worker",
          "value": 18.435546875,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk4",
          "role": "worker",
          "value": 18.80078125,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk5",
          "role": "worker",
          "value": 18.796875,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk6",
          "role": "worker",
          "value": 18.8046875,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "six",
      "scenario": "worker",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 15,
      "min": 0.06667430975615181,
      "max": 0.20008035940853797,
      "median": 0.13332595567935704,
      "mean": 0.15553804546772024,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.13332595567935704,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.06667430975615181,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.13334470564544396,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.19998733596194007,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.13329023277249832,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.19992264013432268,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.13331844073027468,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.13331012069967915,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.13324707856414839,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.19996262128048256,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.13330068957629096,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.19995100619157383,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.20008035940853797,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.1333072721260059,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.2000479134890963,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "six",
      "scenario": "worker",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 15,
      "min": 1.0009913618249242,
      "max": 2.0009971288852775,
      "median": 1.0079713407621205,
      "mean": 1.1396031247164093,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.0042752781927382,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.002793502919747,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk6",
          "role": "worker",
          "value": 2.0002914104538405,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.007632084522259,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.0050292154404958,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.011371387571415,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.008804754074722,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.0096813956918824,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.0096167367251836,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.0076851389272123,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk5",
          "role": "worker",
          "value": 2.0009971288852775,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.0098081545161097,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.0079713407621205,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.0070979802382118,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.0009913618249242,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "six",
      "scenario": "follower",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 10,
      "min": 24.771484375,
      "max": 25.09765625,
      "median": 25.03125,
      "mean": 24.9841796875,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk2",
          "role": "follower",
          "value": 25.080078125,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk3",
          "role": "follower",
          "value": 25.0234375,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk2",
          "role": "follower",
          "value": 25.0390625,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk3",
          "role": "follower",
          "value": 25.0859375,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk2",
          "role": "follower",
          "value": 24.943359375,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk3",
          "role": "follower",
          "value": 24.841796875,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk2",
          "role": "follower",
          "value": 25.09765625,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk3",
          "role": "follower",
          "value": 24.771484375,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk2",
          "role": "follower",
          "value": 24.900390625,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk3",
          "role": "follower",
          "value": 25.05859375,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk3-idle.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "six",
      "scenario": "follower",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 10,
      "min": 25.27734375,
      "max": 25.5869140625,
      "median": 25.43798828125,
      "mean": 25.4232421875,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk2",
          "role": "follower",
          "value": 25.42578125,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk3",
          "role": "follower",
          "value": 25.4892578125,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk2",
          "role": "follower",
          "value": 25.5283203125,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk3",
          "role": "follower",
          "value": 25.5869140625,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk2",
          "role": "follower",
          "value": 25.30078125,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk3",
          "role": "follower",
          "value": 25.27734375,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk2",
          "role": "follower",
          "value": 25.5595703125,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk3",
          "role": "follower",
          "value": 25.2939453125,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk2",
          "role": "follower",
          "value": 25.3203125,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk3",
          "role": "follower",
          "value": 25.4501953125,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk3-peak.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "six",
      "scenario": "follower",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 10,
      "min": 0.19995391179639388,
      "max": 0.4662896826491972,
      "median": 0.36657695335039536,
      "mean": 0.35326124874048387,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.26672870171683544,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.19995391179639388,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.3999070435805944,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.3996792675130289,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.333253060558034,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.4662896826491972,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.3334746391877618,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.3999346629940544,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.3999194349234312,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.3334720824855073,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk3-idle.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "six",
      "scenario": "follower",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 10,
      "min": 1.9964465447594482,
      "max": 2.9996099337238284,
      "median": 2.49690125298323,
      "mean": 2.499622593919189,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.998628844678366,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk3",
          "role": "follower",
          "value": 2.9996099337238284,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk2",
          "role": "follower",
          "value": 2.0158549816503775,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk3",
          "role": "follower",
          "value": 2.9904935887121953,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk2",
          "role": "follower",
          "value": 2.977947524316083,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.9964465447594482,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk2",
          "role": "follower",
          "value": 2.9959620094480837,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk3",
          "role": "follower",
          "value": 2.0132660117177457,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk2",
          "role": "follower",
          "value": 2.9949792557104575,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk3",
          "role": "follower",
          "value": 2.013037244475306,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk3-peak.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "six",
      "scenario": "leader",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 26.404296875,
      "max": 26.634765625,
      "median": 26.4765625,
      "mean": 26.489453125,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk1",
          "role": "leader",
          "value": 26.427734375,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk1",
          "role": "leader",
          "value": 26.404296875,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk1",
          "role": "leader",
          "value": 26.4765625,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk1",
          "role": "leader",
          "value": 26.634765625,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk1",
          "role": "leader",
          "value": 26.50390625,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk1-idle.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "six",
      "scenario": "leader",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 27.78125,
      "max": 28.1025390625,
      "median": 28.01171875,
      "mean": 27.958984375,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk1",
          "role": "leader",
          "value": 27.78125,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk1",
          "role": "leader",
          "value": 27.82421875,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk1",
          "role": "leader",
          "value": 28.01171875,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk1",
          "role": "leader",
          "value": 28.0751953125,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk1",
          "role": "leader",
          "value": 28.1025390625,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk1-peak.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "six",
      "scenario": "leader",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 0.533386304887367,
      "max": 0.7330995093876287,
      "median": 0.6665999817820891,
      "mean": 0.6532186944176638,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.533386304887367,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.7328802651410865,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.7330995093876287,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6665999817820891,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6001274108901474,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk1-idle.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "six",
      "scenario": "leader",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 4.986767060074947,
      "max": 6.00650478640397,
      "median": 5.96496579342149,
      "mean": 5.595592619480203,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk1",
          "role": "leader",
          "value": 5.976450222227279,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk1",
          "role": "leader",
          "value": 6.00650478640397,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk1",
          "role": "leader",
          "value": 5.96496579342149,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk1",
          "role": "leader",
          "value": 5.043275235273328,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk1",
          "role": "leader",
          "value": 4.986767060074947,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk1-peak.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "six",
      "scenario": "cgroup",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "cgroup v2 memory.current",
      "status": "recorded",
      "n": 30,
      "min": 2.408203125,
      "max": 32.46875,
      "median": 15.203125,
      "mean": 14.58125,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk1",
          "role": "leader",
          "value": 32.46875,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk1-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk2",
          "role": "follower",
          "value": 22.9375,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk3",
          "role": "follower",
          "value": 21.078125,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk3-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk4",
          "role": "worker",
          "value": 2.44921875,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk5",
          "role": "worker",
          "value": 3.52734375,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk6",
          "role": "worker",
          "value": 2.44140625,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk1",
          "role": "leader",
          "value": 27.56640625,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk2",
          "role": "follower",
          "value": 22.603515625,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk3",
          "role": "follower",
          "value": 22.109375,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk4",
          "role": "worker",
          "value": 3.267578125,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk5",
          "role": "worker",
          "value": 2.408203125,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk6",
          "role": "worker",
          "value": 3.255859375,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk1",
          "role": "leader",
          "value": 29.666015625,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk2",
          "role": "follower",
          "value": 24.89453125,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk3",
          "role": "follower",
          "value": 26.19140625,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk4",
          "role": "worker",
          "value": 2.44140625,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk5",
          "role": "worker",
          "value": 5.875,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk6",
          "role": "worker",
          "value": 2.44921875,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk1",
          "role": "leader",
          "value": 24.66015625,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk2",
          "role": "follower",
          "value": 22.98828125,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk3",
          "role": "follower",
          "value": 26.888671875,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk4",
          "role": "worker",
          "value": 6.154296875,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk5",
          "role": "worker",
          "value": 8.599609375,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk6",
          "role": "worker",
          "value": 9.328125,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk1",
          "role": "leader",
          "value": 24.609375,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk2",
          "role": "follower",
          "value": 26.802734375,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk3",
          "role": "follower",
          "value": 22.21484375,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk4",
          "role": "worker",
          "value": 2.447265625,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk5",
          "role": "worker",
          "value": 2.4453125,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk6",
          "role": "worker",
          "value": 2.66796875,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "six",
      "scenario": "cgroup",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "cgroup v2 memory.current",
      "status": "recorded",
      "n": 30,
      "min": 3.05859375,
      "max": 34.84375,
      "median": 16.224609375,
      "mean": 15.785546875,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk1",
          "role": "leader",
          "value": 34.84375,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk1-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk2",
          "role": "follower",
          "value": 24.21484375,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk3",
          "role": "follower",
          "value": 22.484375,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk3-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk4",
          "role": "worker",
          "value": 3.0703125,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk5",
          "role": "worker",
          "value": 4.1484375,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk6",
          "role": "worker",
          "value": 3.0703125,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk1",
          "role": "leader",
          "value": 29.99609375,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk2",
          "role": "follower",
          "value": 24.06640625,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk3",
          "role": "follower",
          "value": 23.55078125,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk4",
          "role": "worker",
          "value": 3.92578125,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk5",
          "role": "worker",
          "value": 3.05859375,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk6",
          "role": "worker",
          "value": 3.91015625,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk1",
          "role": "leader",
          "value": 32.22265625,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk2",
          "role": "follower",
          "value": 26.546875,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk3",
          "role": "follower",
          "value": 27.5625,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk4",
          "role": "worker",
          "value": 3.06640625,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk5",
          "role": "worker",
          "value": 6.5078125,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk6",
          "role": "worker",
          "value": 3.078125,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk1",
          "role": "leader",
          "value": 27.0390625,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk2",
          "role": "follower",
          "value": 24.37890625,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk3",
          "role": "follower",
          "value": 28.3515625,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk4",
          "role": "worker",
          "value": 6.80078125,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk5",
          "role": "worker",
          "value": 9.23828125,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk6",
          "role": "worker",
          "value": 9.96484375,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk1",
          "role": "leader",
          "value": 27.3203125,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk2",
          "role": "follower",
          "value": 28.1640625,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk3",
          "role": "follower",
          "value": 23.546875,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk4",
          "role": "worker",
          "value": 3.078125,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk5",
          "role": "worker",
          "value": 3.0703125,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk6",
          "role": "worker",
          "value": 3.2890625,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "six",
      "scenario": "cgroup",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "cgroup v2 usage_usec",
      "status": "recorded",
      "n": 30,
      "min": 0.11181620291898703,
      "max": 0.7130991605301421,
      "median": 0.23186851932117,
      "mean": 0.3006133839758036,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.5256588707953113,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk1-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.28311918043733497,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.27526988523970225,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk3-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.11714685095766705,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.11579327375350884,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.11181620291898703,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.7130991605301421,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.38447063169838347,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.3948631323394969,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.14693069573123738,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.16841220910805163,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.1748256847094607,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6838752096027467,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.3864802393903632,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.4138187707888011,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.149736606706208,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.12352515784032271,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.16082922382692708,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6851981212738094,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.3749055283604494,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.3503360992050751,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.14371980133499215,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.13461370136861742,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.18846715340263775,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6209785043774084,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.3776172611025345,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.35920945781173874,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.15608935771991408,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.14343862480758235,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.15415692213469762,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "six",
      "scenario": "cgroup",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "cgroup v2 usage_usec",
      "status": "recorded",
      "n": 30,
      "min": 0.3208082100861584,
      "max": 6.088508663894041,
      "median": 1.473950197814022,
      "mean": 1.9658275024653926,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk1",
          "role": "leader",
          "value": 6.088508663894041,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk1-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk2",
          "role": "follower",
          "value": 2.6684693019723205,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk3",
          "role": "follower",
          "value": 2.692549863508299,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk3-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.4161220181576899,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.34015289728837644,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202000.750909Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.3208082100861584,
          "raw": "raw/trials/six/public/round-01/20261204T202000.750909Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk1",
          "role": "leader",
          "value": 5.608273519065387,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk2",
          "role": "follower",
          "value": 2.564691904877588,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk3",
          "role": "follower",
          "value": 2.60093195722262,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.44651899795970124,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.42482425178324035,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204656.076471Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.3577087878493719,
          "raw": "raw/trials/six/public/round-02/20261204T204656.076471Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk1",
          "role": "leader",
          "value": 5.167449866841037,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk2",
          "role": "follower",
          "value": 2.372828587375055,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk3",
          "role": "follower",
          "value": 2.322665910173142,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.5412378772209151,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.47670714783482065,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205852.114169Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.47388341921949584,
          "raw": "raw/trials/six/public/round-03/20261204T205852.114169Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk1",
          "role": "leader",
          "value": 5.264271556083006,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk2",
          "role": "follower",
          "value": 2.3715036612787883,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk3",
          "role": "follower",
          "value": 2.3963905337476326,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.4526849559975972,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.43061458213611176,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211047.164403Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.43001917611409657,
          "raw": "raw/trials/six/public/round-04/20261204T211047.164403Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk1",
          "role": "leader",
          "value": 5.358779882756538,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk2",
          "role": "follower",
          "value": 2.3547525234814186,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk3",
          "role": "follower",
          "value": 2.345087737951508,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.5449549618717627,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.6252344854549017,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212243.296846Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.5161978347591583,
          "raw": "raw/trials/six/public/round-05/20261204T212243.296846Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "single",
      "scenario": "single-shim",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 0.5546875,
      "max": 1.3046875,
      "median": 1.302734375,
      "mean": 1.153515625,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T201832.890659Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.30078125,
          "raw": "raw/trials/single/public/round-01/20261204T201832.890659Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204527.901084Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.3046875,
          "raw": "raw/trials/single/public/round-02/20261204T204527.901084Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205724.679819Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.302734375,
          "raw": "raw/trials/single/public/round-03/20261204T205724.679819Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210920.003762Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.3046875,
          "raw": "raw/trials/single/public/round-04/20261204T210920.003762Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212116.004501Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.5546875,
          "raw": "raw/trials/single/public/round-05/20261204T212116.004501Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "single",
      "scenario": "single-shim",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 0.5546875,
      "max": 1.3046875,
      "median": 1.302734375,
      "mean": 1.153515625,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T201832.890659Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.30078125,
          "raw": "raw/trials/single/public/round-01/20261204T201832.890659Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204527.901084Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.3046875,
          "raw": "raw/trials/single/public/round-02/20261204T204527.901084Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205724.679819Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.302734375,
          "raw": "raw/trials/single/public/round-03/20261204T205724.679819Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210920.003762Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.3046875,
          "raw": "raw/trials/single/public/round-04/20261204T210920.003762Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212116.004501Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.5546875,
          "raw": "raw/trials/single/public/round-05/20261204T212116.004501Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "single",
      "scenario": "single-shim",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 0.0,
      "max": 0.0,
      "median": 0.0,
      "mean": 0.0,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T201832.890659Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/public/round-01/20261204T201832.890659Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204527.901084Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/public/round-02/20261204T204527.901084Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205724.679819Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/public/round-03/20261204T205724.679819Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210920.003762Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/public/round-04/20261204T210920.003762Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212116.004501Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/public/round-05/20261204T212116.004501Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "single",
      "scenario": "single-shim",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 0.0,
      "max": 1.006010482057809,
      "median": 0.0,
      "mean": 0.40117918743596825,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T201832.890659Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/public/round-01/20261204T201832.890659Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204527.901084Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.006010482057809,
          "raw": "raw/trials/single/public/round-02/20261204T204527.901084Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205724.679819Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/public/round-03/20261204T205724.679819Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210920.003762Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/public/round-04/20261204T210920.003762Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212116.004501Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.9998854551220321,
          "raw": "raw/trials/single/public/round-05/20261204T212116.004501Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "single",
      "scenario": "single",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 21.09375,
      "max": 22.60546875,
      "median": 22.3984375,
      "mean": 22.181640625,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T201832.890659Z",
          "node": "kubecrun",
          "role": "single",
          "value": 22.3984375,
          "raw": "raw/trials/single/public/round-01/20261204T201832.890659Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204527.901084Z",
          "node": "kubecrun",
          "role": "single",
          "value": 22.53515625,
          "raw": "raw/trials/single/public/round-02/20261204T204527.901084Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205724.679819Z",
          "node": "kubecrun",
          "role": "single",
          "value": 22.275390625,
          "raw": "raw/trials/single/public/round-03/20261204T205724.679819Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210920.003762Z",
          "node": "kubecrun",
          "role": "single",
          "value": 22.60546875,
          "raw": "raw/trials/single/public/round-04/20261204T210920.003762Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212116.004501Z",
          "node": "kubecrun",
          "role": "single",
          "value": 21.09375,
          "raw": "raw/trials/single/public/round-05/20261204T212116.004501Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "single",
      "scenario": "single",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 21.19921875,
      "max": 22.7197265625,
      "median": 22.6533203125,
      "mean": 22.3505859375,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T201832.890659Z",
          "node": "kubecrun",
          "role": "single",
          "value": 22.6533203125,
          "raw": "raw/trials/single/public/round-01/20261204T201832.890659Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204527.901084Z",
          "node": "kubecrun",
          "role": "single",
          "value": 22.7197265625,
          "raw": "raw/trials/single/public/round-02/20261204T204527.901084Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205724.679819Z",
          "node": "kubecrun",
          "role": "single",
          "value": 22.4609375,
          "raw": "raw/trials/single/public/round-03/20261204T205724.679819Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210920.003762Z",
          "node": "kubecrun",
          "role": "single",
          "value": 22.7197265625,
          "raw": "raw/trials/single/public/round-04/20261204T210920.003762Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212116.004501Z",
          "node": "kubecrun",
          "role": "single",
          "value": 21.19921875,
          "raw": "raw/trials/single/public/round-05/20261204T212116.004501Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "single",
      "scenario": "single",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 0.06665798889414754,
      "max": 0.13327051313178456,
      "median": 0.06666659475118869,
      "mean": 0.07998787501552694,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T201832.890659Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.06666659475118869,
          "raw": "raw/trials/single/public/round-01/20261204T201832.890659Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204527.901084Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.13327051313178456,
          "raw": "raw/trials/single/public/round-02/20261204T204527.901084Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205724.679819Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.06665798889414754,
          "raw": "raw/trials/single/public/round-03/20261204T205724.679819Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210920.003762Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0666642361597248,
          "raw": "raw/trials/single/public/round-04/20261204T210920.003762Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212116.004501Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0666800421407891,
          "raw": "raw/trials/single/public/round-05/20261204T212116.004501Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "single",
      "scenario": "single",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 1.0019802717258677,
      "max": 1.0083356435563346,
      "median": 1.0044918242612384,
      "mean": 1.0053379103362836,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T201832.890659Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.0036084309583482,
          "raw": "raw/trials/single/public/round-01/20261204T201832.890659Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204527.901084Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.0044918242612384,
          "raw": "raw/trials/single/public/round-02/20261204T204527.901084Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205724.679819Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.0083356435563346,
          "raw": "raw/trials/single/public/round-03/20261204T205724.679819Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210920.003762Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.0082733811796292,
          "raw": "raw/trials/single/public/round-04/20261204T210920.003762Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212116.004501Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.0019802717258677,
          "raw": "raw/trials/single/public/round-05/20261204T212116.004501Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "single",
      "scenario": "single-cgroup",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "cgroup v2 memory.current",
      "status": "recorded",
      "n": 5,
      "min": 3.29296875,
      "max": 13.015625,
      "median": 7.8359375,
      "mean": 7.2046875,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T201832.890659Z",
          "node": "kubecrun",
          "role": "single",
          "value": 8.1484375,
          "raw": "raw/trials/single/public/round-01/20261204T201832.890659Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204527.901084Z",
          "node": "kubecrun",
          "role": "single",
          "value": 3.73046875,
          "raw": "raw/trials/single/public/round-02/20261204T204527.901084Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205724.679819Z",
          "node": "kubecrun",
          "role": "single",
          "value": 13.015625,
          "raw": "raw/trials/single/public/round-03/20261204T205724.679819Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210920.003762Z",
          "node": "kubecrun",
          "role": "single",
          "value": 3.29296875,
          "raw": "raw/trials/single/public/round-04/20261204T210920.003762Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212116.004501Z",
          "node": "kubecrun",
          "role": "single",
          "value": 7.8359375,
          "raw": "raw/trials/single/public/round-05/20261204T212116.004501Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "single",
      "scenario": "single-cgroup",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "cgroup v2 memory.current",
      "status": "recorded",
      "n": 5,
      "min": 4.3828125,
      "max": 14.24609375,
      "median": 8.85546875,
      "mean": 8.3234375,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T201832.890659Z",
          "node": "kubecrun",
          "role": "single",
          "value": 9.375,
          "raw": "raw/trials/single/public/round-01/20261204T201832.890659Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204527.901084Z",
          "node": "kubecrun",
          "role": "single",
          "value": 4.7578125,
          "raw": "raw/trials/single/public/round-02/20261204T204527.901084Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205724.679819Z",
          "node": "kubecrun",
          "role": "single",
          "value": 14.24609375,
          "raw": "raw/trials/single/public/round-03/20261204T205724.679819Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210920.003762Z",
          "node": "kubecrun",
          "role": "single",
          "value": 4.3828125,
          "raw": "raw/trials/single/public/round-04/20261204T210920.003762Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212116.004501Z",
          "node": "kubecrun",
          "role": "single",
          "value": 8.85546875,
          "raw": "raw/trials/single/public/round-05/20261204T212116.004501Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "single",
      "scenario": "single-cgroup",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "cgroup v2 usage_usec",
      "status": "recorded",
      "n": 5,
      "min": 0.07847991534109933,
      "max": 0.13458032905275463,
      "median": 0.1104146201296835,
      "mean": 0.10692701488977989,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T201832.890659Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.07847991534109933,
          "raw": "raw/trials/single/public/round-01/20261204T201832.890659Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204527.901084Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.1104146201296835,
          "raw": "raw/trials/single/public/round-02/20261204T204527.901084Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205724.679819Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.12900987170573314,
          "raw": "raw/trials/single/public/round-03/20261204T205724.679819Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210920.003762Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.08215033821962887,
          "raw": "raw/trials/single/public/round-04/20261204T210920.003762Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212116.004501Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.13458032905275463,
          "raw": "raw/trials/single/public/round-05/20261204T212116.004501Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "single",
      "scenario": "single-cgroup",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "cgroup v2 usage_usec",
      "status": "recorded",
      "n": 5,
      "min": 1.170387060086216,
      "max": 1.6021604991819072,
      "median": 1.563690412055389,
      "mean": 1.4339144043785335,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T201832.890659Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.6021604991819072,
          "raw": "raw/trials/single/public/round-01/20261204T201832.890659Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204527.901084Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.5943149801669003,
          "raw": "raw/trials/single/public/round-02/20261204T204527.901084Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205724.679819Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.170387060086216,
          "raw": "raw/trials/single/public/round-03/20261204T205724.679819Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210920.003762Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.2390190704022552,
          "raw": "raw/trials/single/public/round-04/20261204T210920.003762Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212116.004501Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.563690412055389,
          "raw": "raw/trials/single/public/round-05/20261204T212116.004501Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Public v0.2.26",
      "fixture": "binary",
      "scenario": "size",
      "metric": "size",
      "phase": "stripped",
      "unit": "MiB",
      "accounting": "file size",
      "status": "recorded",
      "n": 1,
      "min": 36.454444885253906,
      "max": 36.454444885253906,
      "median": 36.454444885253906,
      "mean": 36.454444885253906,
      "bytes": 38225256,
      "observations": []
    },
    {
      "build": "Public v0.2.26",
      "fixture": "binary",
      "scenario": "size",
      "metric": "size",
      "phase": "unstripped",
      "unit": "MiB",
      "accounting": "file size",
      "status": "unrecorded",
      "n": 0,
      "min": null,
      "max": null,
      "median": null,
      "mean": null,
      "bytes": null,
      "observations": []
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "six",
      "scenario": "shim",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 30,
      "min": 1.216796875,
      "max": 1.2265625,
      "median": 1.22265625,
      "mean": 1.2227213541666666,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk1-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk3-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.216796875,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.2265625,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.224609375,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.224609375,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "six",
      "scenario": "shim",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 30,
      "min": 1.216796875,
      "max": 1.2265625,
      "median": 1.22265625,
      "mean": 1.2227213541666666,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk1-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk3-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.216796875,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.2265625,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.224609375,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.224609375,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.22265625,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "six",
      "scenario": "shim",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 30,
      "min": 0.0,
      "max": 0.0,
      "median": 0.0,
      "mean": 0.0,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk1-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk3-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "six",
      "scenario": "shim",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 30,
      "min": 0.0,
      "max": 1.0067910442026242,
      "median": 0.0,
      "mean": 0.29962220471462125,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk1-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk3-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.9941951065364911,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.9958011546413968,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.9938440020454542,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.0055067724671887,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.9933598592004583,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.0010053447028722,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.0067910442026242,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.9997179455771426,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.9984449120650096,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "six",
      "scenario": "worker",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 15,
      "min": 20.529296875,
      "max": 20.91796875,
      "median": 20.78125,
      "mean": 20.78046875,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk4",
          "role": "worker",
          "value": 20.75,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk5",
          "role": "worker",
          "value": 20.529296875,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk6",
          "role": "worker",
          "value": 20.7734375,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk4",
          "role": "worker",
          "value": 20.89453125,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk5",
          "role": "worker",
          "value": 20.802734375,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk6",
          "role": "worker",
          "value": 20.74609375,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk4",
          "role": "worker",
          "value": 20.80859375,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk5",
          "role": "worker",
          "value": 20.8828125,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk6",
          "role": "worker",
          "value": 20.91796875,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk4",
          "role": "worker",
          "value": 20.72265625,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk5",
          "role": "worker",
          "value": 20.7109375,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk6",
          "role": "worker",
          "value": 20.78125,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk4",
          "role": "worker",
          "value": 20.8125,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk5",
          "role": "worker",
          "value": 20.90625,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk6",
          "role": "worker",
          "value": 20.66796875,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "six",
      "scenario": "worker",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 15,
      "min": 20.525390625,
      "max": 20.921875,
      "median": 20.8046875,
      "mean": 20.790234375,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk4",
          "role": "worker",
          "value": 20.75390625,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk5",
          "role": "worker",
          "value": 20.525390625,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk6",
          "role": "worker",
          "value": 20.77734375,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk4",
          "role": "worker",
          "value": 20.91015625,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk5",
          "role": "worker",
          "value": 20.8203125,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk6",
          "role": "worker",
          "value": 20.765625,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk4",
          "role": "worker",
          "value": 20.8046875,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk5",
          "role": "worker",
          "value": 20.8828125,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk6",
          "role": "worker",
          "value": 20.921875,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk4",
          "role": "worker",
          "value": 20.75390625,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk5",
          "role": "worker",
          "value": 20.73828125,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk6",
          "role": "worker",
          "value": 20.8125,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk4",
          "role": "worker",
          "value": 20.8125,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk5",
          "role": "worker",
          "value": 20.91015625,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk6",
          "role": "worker",
          "value": 20.6640625,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "six",
      "scenario": "worker",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 15,
      "min": 0.06664475475545682,
      "max": 0.20000195543245172,
      "median": 0.13330831171871257,
      "mean": 0.13332581298584756,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.13338032734855634,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.13334571934604852,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.13335610594210698,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.13325678004940084,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0666991596959058,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.2000017173880803,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.06666964588424122,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.20000195543245172,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.1999901952940182,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.19996305979748658,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.06664475475545682,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.06668024249731815,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.13329305028077718,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.13330831171871257,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.13329616935715208,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "six",
      "scenario": "worker",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 15,
      "min": 0.9979589573750742,
      "max": 2.0065233337690533,
      "median": 1.0048842711513435,
      "mean": 1.1363407580126752,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.000208440438362,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.004668721670992,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.0048842711513435,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.9816738488372887,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk5",
          "role": "worker",
          "value": 2.0065233337690533,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.002163922449549,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.0098136609936847,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.0082787682524155,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.0077956114713706,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.0006495436330622,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.0067910442026242,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.0073236336582654,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.0015474398704243,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.9979589573750742,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.0048301724166186,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "six",
      "scenario": "follower",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 10,
      "min": 28.923828125,
      "max": 29.373046875,
      "median": 29.2080078125,
      "mean": 29.1806640625,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk2",
          "role": "follower",
          "value": 29.228515625,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk3",
          "role": "follower",
          "value": 29.150390625,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk2",
          "role": "follower",
          "value": 29.2265625,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk3",
          "role": "follower",
          "value": 29.224609375,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk2",
          "role": "follower",
          "value": 29.373046875,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk3",
          "role": "follower",
          "value": 29.068359375,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk2",
          "role": "follower",
          "value": 29.1796875,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk3",
          "role": "follower",
          "value": 28.923828125,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk2",
          "role": "follower",
          "value": 29.19140625,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk3",
          "role": "follower",
          "value": 29.240234375,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk3-idle.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "six",
      "scenario": "follower",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 10,
      "min": 29.55078125,
      "max": 29.8447265625,
      "median": 29.69189453125,
      "mean": 29.69091796875,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk2",
          "role": "follower",
          "value": 29.6884765625,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk3",
          "role": "follower",
          "value": 29.6376953125,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk2",
          "role": "follower",
          "value": 29.7626953125,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk3",
          "role": "follower",
          "value": 29.6953125,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk2",
          "role": "follower",
          "value": 29.8447265625,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk3",
          "role": "follower",
          "value": 29.62890625,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk2",
          "role": "follower",
          "value": 29.6728515625,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk3",
          "role": "follower",
          "value": 29.55078125,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk2",
          "role": "follower",
          "value": 29.7314453125,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk3",
          "role": "follower",
          "value": 29.6962890625,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk3-peak.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "six",
      "scenario": "follower",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 10,
      "min": 0.26666482687491544,
      "max": 0.40000326749335774,
      "median": 0.36656473079883384,
      "mean": 0.35992690825607265,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.399989079044843,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.33329809059321286,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.26666482687491544,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.33321778189251916,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.3998664860997839,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.3997359481569151,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.40000326749335774,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.3997931367430391,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.3333935134407526,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.3333069522213878,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk3-idle.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "six",
      "scenario": "follower",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 10,
      "min": 1.998418663302241,
      "max": 3.015599515356971,
      "median": 2.9922634873188283,
      "mean": 2.7977248966308816,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk2",
          "role": "follower",
          "value": 2.986157279729368,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk3",
          "role": "follower",
          "value": 2.9952201049524927,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk2",
          "role": "follower",
          "value": 2.989306869685164,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.006108044801856,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.998418663302241,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk3",
          "role": "follower",
          "value": 2.9824132518530346,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk2",
          "role": "follower",
          "value": 2.9970679444533976,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk3",
          "role": "follower",
          "value": 2.997156938887968,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk2",
          "role": "follower",
          "value": 2.0098003532863236,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.015599515356971,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk3-peak.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "six",
      "scenario": "leader",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 30.939453125,
      "max": 31.318359375,
      "median": 31.25,
      "mean": 31.19375,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk1",
          "role": "leader",
          "value": 30.939453125,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk1",
          "role": "leader",
          "value": 31.25,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk1",
          "role": "leader",
          "value": 31.318359375,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk1",
          "role": "leader",
          "value": 31.15234375,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk1",
          "role": "leader",
          "value": 31.30859375,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk1-idle.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "six",
      "scenario": "leader",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 32.5654296875,
      "max": 32.9384765625,
      "median": 32.7744140625,
      "mean": 32.7912109375,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk1",
          "role": "leader",
          "value": 32.5654296875,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk1",
          "role": "leader",
          "value": 32.9384765625,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk1",
          "role": "leader",
          "value": 32.9384765625,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk1",
          "role": "leader",
          "value": 32.7744140625,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk1",
          "role": "leader",
          "value": 32.7392578125,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk1-peak.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "six",
      "scenario": "leader",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 0.5996322377933178,
      "max": 0.7330624482366653,
      "median": 0.6662192171849248,
      "mean": 0.6531130221973032,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6000067526759969,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.5996322377933178,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6662192171849248,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.7330624482366653,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6666444550956111,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk1-idle.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "six",
      "scenario": "leader",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 4.994170115445776,
      "max": 6.977704934879941,
      "median": 6.013814694563764,
      "mean": 6.004207297412927,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk1",
          "role": "leader",
          "value": 5.99374019767495,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk1",
          "role": "leader",
          "value": 6.977704934879941,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk1",
          "role": "leader",
          "value": 6.0416065445002065,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk1",
          "role": "leader",
          "value": 4.994170115445776,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk1",
          "role": "leader",
          "value": 6.013814694563764,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk1-peak.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "six",
      "scenario": "cgroup",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "cgroup v2 memory.current",
      "status": "recorded",
      "n": 30,
      "min": 3.28125,
      "max": 36.001953125,
      "median": 18.2158203125,
      "mean": 18.6796875,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk1",
          "role": "leader",
          "value": 36.001953125,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk1-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk2",
          "role": "follower",
          "value": 29.4453125,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk3",
          "role": "follower",
          "value": 29.619140625,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk3-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk4",
          "role": "worker",
          "value": 8.56640625,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk5",
          "role": "worker",
          "value": 10.9453125,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk6",
          "role": "worker",
          "value": 6.328125,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk1",
          "role": "leader",
          "value": 30.693359375,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk2",
          "role": "follower",
          "value": 28.87890625,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk3",
          "role": "follower",
          "value": 30.408203125,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk4",
          "role": "worker",
          "value": 3.28125,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk5",
          "role": "worker",
          "value": 6.708984375,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk6",
          "role": "worker",
          "value": 7.3828125,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk1",
          "role": "leader",
          "value": 34.689453125,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk2",
          "role": "follower",
          "value": 25.486328125,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk3",
          "role": "follower",
          "value": 33.44140625,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk4",
          "role": "worker",
          "value": 5.42578125,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk5",
          "role": "worker",
          "value": 3.95703125,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk6",
          "role": "worker",
          "value": 3.66015625,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk1",
          "role": "leader",
          "value": 32.66796875,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk2",
          "role": "follower",
          "value": 31.322265625,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk3",
          "role": "follower",
          "value": 34.00390625,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk4",
          "role": "worker",
          "value": 8.10546875,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk5",
          "role": "worker",
          "value": 6.271484375,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk6",
          "role": "worker",
          "value": 5.484375,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk1",
          "role": "leader",
          "value": 30.35546875,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk2",
          "role": "follower",
          "value": 28.5,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk3",
          "role": "follower",
          "value": 29.98046875,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk4",
          "role": "worker",
          "value": 5.515625,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk5",
          "role": "worker",
          "value": 4.51953125,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk6",
          "role": "worker",
          "value": 8.744140625,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "six",
      "scenario": "cgroup",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "cgroup v2 memory.current",
      "status": "recorded",
      "n": 30,
      "min": 4.0,
      "max": 38.71484375,
      "median": 19.314453125,
      "mean": 20.047916666666666,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk1",
          "role": "leader",
          "value": 38.71484375,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk1-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk2",
          "role": "follower",
          "value": 30.92578125,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk3",
          "role": "follower",
          "value": 31.12890625,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk3-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk4",
          "role": "worker",
          "value": 9.265625,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk5",
          "role": "worker",
          "value": 11.64453125,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk6",
          "role": "worker",
          "value": 7.0234375,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk1",
          "role": "leader",
          "value": 33.890625,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk2",
          "role": "follower",
          "value": 30.83984375,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk3",
          "role": "follower",
          "value": 31.90625,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk4",
          "role": "worker",
          "value": 4.0,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk5",
          "role": "worker",
          "value": 7.41796875,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk6",
          "role": "worker",
          "value": 8.1015625,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk1",
          "role": "leader",
          "value": 37.4140625,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk2",
          "role": "follower",
          "value": 26.984375,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk3",
          "role": "follower",
          "value": 35.015625,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk4",
          "role": "worker",
          "value": 6.12109375,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk5",
          "role": "worker",
          "value": 4.65234375,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk6",
          "role": "worker",
          "value": 4.35546875,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk1",
          "role": "leader",
          "value": 35.37890625,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk2",
          "role": "follower",
          "value": 32.87109375,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk3",
          "role": "follower",
          "value": 36.1171875,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk4",
          "role": "worker",
          "value": 8.83203125,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk5",
          "role": "worker",
          "value": 6.9921875,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk6",
          "role": "worker",
          "value": 6.20703125,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk1",
          "role": "leader",
          "value": 32.87109375,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk2",
          "role": "follower",
          "value": 30.4453125,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk3",
          "role": "follower",
          "value": 31.4609375,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk4",
          "role": "worker",
          "value": 6.20703125,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk5",
          "role": "worker",
          "value": 5.21484375,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk6",
          "role": "worker",
          "value": 9.4375,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "six",
      "scenario": "cgroup",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "cgroup v2 usage_usec",
      "status": "recorded",
      "n": 30,
      "min": 0.12306929921462414,
      "max": 0.7340287578275227,
      "median": 0.24837614438002048,
      "mean": 0.30546389262706014,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6397538666699335,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk1-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.35220371706828574,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.3426571009770703,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk3-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.13373378521603002,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.13723941435095313,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.12920206324201033,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6886842876860454,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.3491375912066549,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.3472929009996592,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.12306929921462414,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.15378158259488042,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.1541613237627323,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6889106437222434,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.37298879379244343,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.4021809997064749,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.14533982802764586,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.15952822638477124,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.1639852938012518,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.7340287578275227,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.3758564035790087,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.3785841108388209,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.14879251279530975,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.1255054021554763,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.14458276980693494,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.636425461946127,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.3745609444804167,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.33276699495878914,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.15735244585645744,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.13884060665503914,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.13276964948819134,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "six",
      "scenario": "cgroup",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "cgroup v2 usage_usec",
      "status": "recorded",
      "n": 30,
      "min": 0.3354384498721156,
      "max": 6.762534624036952,
      "median": 1.6094525130935935,
      "mean": 2.184692343960806,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk1",
          "role": "leader",
          "value": 6.116412080387364,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk1-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk2",
          "role": "follower",
          "value": 2.887912705226272,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk3",
          "role": "follower",
          "value": 2.878007158178685,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk3-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.3383148423166891,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.3952308909389344,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202259.359486Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.4320991250184651,
          "raw": "raw/trials/six/pre/round-01/20261204T202259.359486Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk1",
          "role": "leader",
          "value": 6.075487686799964,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk2",
          "role": "follower",
          "value": 2.7726817651953124,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk3",
          "role": "follower",
          "value": 2.741169722453319,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.42997343197357696,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.5213440716494987,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203456.234347Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.40870392858508076,
          "raw": "raw/trials/six/pre/round-02/20261204T203456.234347Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk1",
          "role": "leader",
          "value": 6.1254841820263515,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk2",
          "role": "follower",
          "value": 2.7991399365833054,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk3",
          "role": "follower",
          "value": 2.7760302548248044,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.44270230897963136,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.4693301902563436,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210151.563516Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.49533248519480577,
          "raw": "raw/trials/six/pre/round-03/20261204T210151.563516Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk1",
          "role": "leader",
          "value": 5.824001421828246,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk2",
          "role": "follower",
          "value": 2.697560954537688,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk3",
          "role": "follower",
          "value": 2.802441643091546,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.4245194221880845,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.350085623011056,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211346.327065Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.40674515128644045,
          "raw": "raw/trials/six/pre/round-04/20261204T211346.327065Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk1",
          "role": "leader",
          "value": 6.762534624036952,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk2",
          "role": "follower",
          "value": 3.0150098722355123,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.075107345793348,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.38967785355783585,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.3354384498721156,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212542.079227Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.35229119079695376,
          "raw": "raw/trials/six/pre/round-05/20261204T212542.079227Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "single",
      "scenario": "single-shim",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 0.71484375,
      "max": 1.22265625,
      "median": 1.22265625,
      "mean": 1.09296875,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202131.987750Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.08203125,
          "raw": "raw/trials/single/pre/round-01/20261204T202131.987750Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203328.008376Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.22265625,
          "raw": "raw/trials/single/pre/round-02/20261204T203328.008376Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210023.839356Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.22265625,
          "raw": "raw/trials/single/pre/round-03/20261204T210023.839356Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211218.287968Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.71484375,
          "raw": "raw/trials/single/pre/round-04/20261204T211218.287968Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212414.786752Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.22265625,
          "raw": "raw/trials/single/pre/round-05/20261204T212414.786752Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "single",
      "scenario": "single-shim",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 0.71484375,
      "max": 1.22265625,
      "median": 1.22265625,
      "mean": 1.09296875,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202131.987750Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.08203125,
          "raw": "raw/trials/single/pre/round-01/20261204T202131.987750Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203328.008376Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.22265625,
          "raw": "raw/trials/single/pre/round-02/20261204T203328.008376Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210023.839356Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.22265625,
          "raw": "raw/trials/single/pre/round-03/20261204T210023.839356Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211218.287968Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.71484375,
          "raw": "raw/trials/single/pre/round-04/20261204T211218.287968Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212414.786752Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.22265625,
          "raw": "raw/trials/single/pre/round-05/20261204T212414.786752Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "single",
      "scenario": "single-shim",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 0.0,
      "max": 0.0,
      "median": 0.0,
      "mean": 0.0,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202131.987750Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/pre/round-01/20261204T202131.987750Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203328.008376Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/pre/round-02/20261204T203328.008376Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210023.839356Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/pre/round-03/20261204T210023.839356Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211218.287968Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/pre/round-04/20261204T211218.287968Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212414.786752Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/pre/round-05/20261204T212414.786752Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "single",
      "scenario": "single-shim",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 0.0,
      "max": 0.0,
      "median": 0.0,
      "mean": 0.0,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202131.987750Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/pre/round-01/20261204T202131.987750Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203328.008376Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/pre/round-02/20261204T203328.008376Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210023.839356Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/pre/round-03/20261204T210023.839356Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211218.287968Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/pre/round-04/20261204T211218.287968Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212414.786752Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/pre/round-05/20261204T212414.786752Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "single",
      "scenario": "single",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 25.3046875,
      "max": 25.69921875,
      "median": 25.37890625,
      "mean": 25.44375,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202131.987750Z",
          "node": "kubecrun",
          "role": "single",
          "value": 25.3046875,
          "raw": "raw/trials/single/pre/round-01/20261204T202131.987750Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203328.008376Z",
          "node": "kubecrun",
          "role": "single",
          "value": 25.69921875,
          "raw": "raw/trials/single/pre/round-02/20261204T203328.008376Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210023.839356Z",
          "node": "kubecrun",
          "role": "single",
          "value": 25.4765625,
          "raw": "raw/trials/single/pre/round-03/20261204T210023.839356Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211218.287968Z",
          "node": "kubecrun",
          "role": "single",
          "value": 25.37890625,
          "raw": "raw/trials/single/pre/round-04/20261204T211218.287968Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212414.786752Z",
          "node": "kubecrun",
          "role": "single",
          "value": 25.359375,
          "raw": "raw/trials/single/pre/round-05/20261204T212414.786752Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "single",
      "scenario": "single",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 25.4423828125,
      "max": 25.8330078125,
      "median": 25.5595703125,
      "mean": 25.603125,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202131.987750Z",
          "node": "kubecrun",
          "role": "single",
          "value": 25.4423828125,
          "raw": "raw/trials/single/pre/round-01/20261204T202131.987750Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203328.008376Z",
          "node": "kubecrun",
          "role": "single",
          "value": 25.8330078125,
          "raw": "raw/trials/single/pre/round-02/20261204T203328.008376Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210023.839356Z",
          "node": "kubecrun",
          "role": "single",
          "value": 25.7314453125,
          "raw": "raw/trials/single/pre/round-03/20261204T210023.839356Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211218.287968Z",
          "node": "kubecrun",
          "role": "single",
          "value": 25.44921875,
          "raw": "raw/trials/single/pre/round-04/20261204T211218.287968Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212414.786752Z",
          "node": "kubecrun",
          "role": "single",
          "value": 25.5595703125,
          "raw": "raw/trials/single/pre/round-05/20261204T212414.786752Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "single",
      "scenario": "single",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 0.0,
      "max": 0.13335065788631412,
      "median": 0.06668583837839959,
      "mean": 0.08000242784597499,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202131.987750Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.06665740117680742,
          "raw": "raw/trials/single/pre/round-01/20261204T202131.987750Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203328.008376Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/pre/round-02/20261204T203328.008376Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210023.839356Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.13331824178835383,
          "raw": "raw/trials/single/pre/round-03/20261204T210023.839356Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211218.287968Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.06668583837839959,
          "raw": "raw/trials/single/pre/round-04/20261204T211218.287968Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212414.786752Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.13335065788631412,
          "raw": "raw/trials/single/pre/round-05/20261204T212414.786752Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "single",
      "scenario": "single",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 0.9990233727332367,
      "max": 2.0018573372505024,
      "median": 1.9922099094042942,
      "mean": 1.6002531487995535,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202131.987750Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.9922099094042942,
          "raw": "raw/trials/single/pre/round-01/20261204T202131.987750Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203328.008376Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.9990233727332367,
          "raw": "raw/trials/single/pre/round-02/20261204T203328.008376Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210023.839356Z",
          "node": "kubecrun",
          "role": "single",
          "value": 2.0002708926864545,
          "raw": "raw/trials/single/pre/round-03/20261204T210023.839356Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211218.287968Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.0079042319232792,
          "raw": "raw/trials/single/pre/round-04/20261204T211218.287968Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212414.786752Z",
          "node": "kubecrun",
          "role": "single",
          "value": 2.0018573372505024,
          "raw": "raw/trials/single/pre/round-05/20261204T212414.786752Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "single",
      "scenario": "single-cgroup",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "cgroup v2 memory.current",
      "status": "recorded",
      "n": 5,
      "min": 6.890625,
      "max": 17.6796875,
      "median": 14.390625,
      "mean": 13.83359375,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202131.987750Z",
          "node": "kubecrun",
          "role": "single",
          "value": 17.6796875,
          "raw": "raw/trials/single/pre/round-01/20261204T202131.987750Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203328.008376Z",
          "node": "kubecrun",
          "role": "single",
          "value": 6.890625,
          "raw": "raw/trials/single/pre/round-02/20261204T203328.008376Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210023.839356Z",
          "node": "kubecrun",
          "role": "single",
          "value": 14.390625,
          "raw": "raw/trials/single/pre/round-03/20261204T210023.839356Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211218.287968Z",
          "node": "kubecrun",
          "role": "single",
          "value": 13.5703125,
          "raw": "raw/trials/single/pre/round-04/20261204T211218.287968Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212414.786752Z",
          "node": "kubecrun",
          "role": "single",
          "value": 16.63671875,
          "raw": "raw/trials/single/pre/round-05/20261204T212414.786752Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "single",
      "scenario": "single-cgroup",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "cgroup v2 memory.current",
      "status": "recorded",
      "n": 5,
      "min": 7.90234375,
      "max": 19.00390625,
      "median": 15.765625,
      "mean": 15.10625,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202131.987750Z",
          "node": "kubecrun",
          "role": "single",
          "value": 19.00390625,
          "raw": "raw/trials/single/pre/round-01/20261204T202131.987750Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203328.008376Z",
          "node": "kubecrun",
          "role": "single",
          "value": 7.90234375,
          "raw": "raw/trials/single/pre/round-02/20261204T203328.008376Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210023.839356Z",
          "node": "kubecrun",
          "role": "single",
          "value": 15.765625,
          "raw": "raw/trials/single/pre/round-03/20261204T210023.839356Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211218.287968Z",
          "node": "kubecrun",
          "role": "single",
          "value": 14.91796875,
          "raw": "raw/trials/single/pre/round-04/20261204T211218.287968Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212414.786752Z",
          "node": "kubecrun",
          "role": "single",
          "value": 17.94140625,
          "raw": "raw/trials/single/pre/round-05/20261204T212414.786752Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "single",
      "scenario": "single-cgroup",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "cgroup v2 usage_usec",
      "status": "recorded",
      "n": 5,
      "min": 0.04218080346468374,
      "max": 0.13149708374169436,
      "median": 0.09776893261548929,
      "mean": 0.0878312375505178,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202131.987750Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.04218080346468374,
          "raw": "raw/trials/single/pre/round-01/20261204T202131.987750Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203328.008376Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.06539328610674318,
          "raw": "raw/trials/single/pre/round-02/20261204T203328.008376Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210023.839356Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.09776893261548929,
          "raw": "raw/trials/single/pre/round-03/20261204T210023.839356Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211218.287968Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.10231608182397849,
          "raw": "raw/trials/single/pre/round-04/20261204T211218.287968Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212414.786752Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.13149708374169436,
          "raw": "raw/trials/single/pre/round-05/20261204T212414.786752Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "single",
      "scenario": "single-cgroup",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "cgroup v2 usage_usec",
      "status": "recorded",
      "n": 5,
      "min": 1.2214332543233941,
      "max": 1.7600383584748116,
      "median": 1.6495498049867556,
      "mean": 1.5742726938053606,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202131.987750Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.6495498049867556,
          "raw": "raw/trials/single/pre/round-01/20261204T202131.987750Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203328.008376Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.5237803538533055,
          "raw": "raw/trials/single/pre/round-02/20261204T203328.008376Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T210023.839356Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.7600383584748116,
          "raw": "raw/trials/single/pre/round-03/20261204T210023.839356Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211218.287968Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.7165616973885367,
          "raw": "raw/trials/single/pre/round-04/20261204T211218.287968Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212414.786752Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.2214332543233941,
          "raw": "raw/trials/single/pre/round-05/20261204T212414.786752Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "binary",
      "scenario": "size",
      "metric": "size",
      "phase": "stripped",
      "unit": "MiB",
      "accounting": "file size",
      "status": "recorded",
      "n": 1,
      "min": 40.89860534667969,
      "max": 40.89860534667969,
      "median": 40.89860534667969,
      "mean": 40.89860534667969,
      "bytes": 42885296,
      "observations": []
    },
    {
      "build": "Pre-Spec 12",
      "fixture": "binary",
      "scenario": "size",
      "metric": "size",
      "phase": "unstripped",
      "unit": "MiB",
      "accounting": "file size",
      "status": "recorded",
      "n": 1,
      "min": 654.8860244750977,
      "max": 654.8860244750977,
      "median": 654.8860244750977,
      "mean": 654.8860244750977,
      "bytes": 686697768,
      "observations": []
    },
    {
      "build": "Spec 12",
      "fixture": "six",
      "scenario": "shim",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 30,
      "min": 1.029296875,
      "max": 1.20703125,
      "median": 1.201171875,
      "mean": 1.190234375,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.203125,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk1-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk3-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.205078125,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.203125,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.197265625,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.203125,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.03125,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.19921875,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.20703125,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.203125,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.19921875,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.029296875,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.205078125,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "six",
      "scenario": "shim",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 30,
      "min": 1.029296875,
      "max": 1.20703125,
      "median": 1.201171875,
      "mean": 1.190234375,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.203125,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk1-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk3-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.205078125,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.203125,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.197265625,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.203125,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.03125,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.19921875,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.20703125,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.203125,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.19921875,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.029296875,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.205078125,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "six",
      "scenario": "shim",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 30,
      "min": 0.0,
      "max": 0.0,
      "median": 0.0,
      "mean": 0.0,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk1-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk3-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "six",
      "scenario": "shim",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 30,
      "min": 0.0,
      "max": 1.0005445403628253,
      "median": 0.0,
      "mean": 0.23306340941850023,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk1-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk3-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.9963082256998476,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.9998158319241279,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.9964865151015394,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.9997090236918552,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.0002875986892248,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.0005445403628253,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.9987505470855872,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "six",
      "scenario": "worker",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 15,
      "min": 22.896484375,
      "max": 23.306640625,
      "median": 23.162109375,
      "mean": 23.150520833333335,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk4",
          "role": "worker",
          "value": 23.306640625,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk5",
          "role": "worker",
          "value": 23.162109375,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk6",
          "role": "worker",
          "value": 23.142578125,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk4",
          "role": "worker",
          "value": 23.201171875,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk5",
          "role": "worker",
          "value": 23.287109375,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk6",
          "role": "worker",
          "value": 23.283203125,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk4",
          "role": "worker",
          "value": 23.095703125,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk5",
          "role": "worker",
          "value": 22.896484375,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk6",
          "role": "worker",
          "value": 23.080078125,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk4",
          "role": "worker",
          "value": 23.267578125,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk5",
          "role": "worker",
          "value": 23.259765625,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk6",
          "role": "worker",
          "value": 23.1953125,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk4",
          "role": "worker",
          "value": 23.146484375,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk5",
          "role": "worker",
          "value": 23.013671875,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk6",
          "role": "worker",
          "value": 22.919921875,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "six",
      "scenario": "worker",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 15,
      "min": 22.923828125,
      "max": 23.318359375,
      "median": 23.169921875,
      "mean": 23.17109375,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk4",
          "role": "worker",
          "value": 23.314453125,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk5",
          "role": "worker",
          "value": 23.169921875,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk6",
          "role": "worker",
          "value": 23.150390625,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk4",
          "role": "worker",
          "value": 23.212890625,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk5",
          "role": "worker",
          "value": 23.318359375,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk6",
          "role": "worker",
          "value": 23.314453125,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk4",
          "role": "worker",
          "value": 23.126953125,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk5",
          "role": "worker",
          "value": 22.927734375,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk6",
          "role": "worker",
          "value": 23.115234375,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk4",
          "role": "worker",
          "value": 23.302734375,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk5",
          "role": "worker",
          "value": 23.291015625,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk6",
          "role": "worker",
          "value": 23.23046875,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk4",
          "role": "worker",
          "value": 23.150390625,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk5",
          "role": "worker",
          "value": 23.017578125,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk6",
          "role": "worker",
          "value": 22.923828125,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "six",
      "scenario": "worker",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 15,
      "min": 0.06665393525846239,
      "max": 0.20004849551622486,
      "median": 0.13335414948044366,
      "mean": 0.15108190131747065,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.13336174596440323,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.13335414948044366,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.20004849551622486,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.1332874956214158,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.13328321739524843,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.06665393525846239,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.19993471578376945,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.1999921401622307,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.06666157146500153,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.1999014338004303,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.19994222903890801,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.1332758309518509,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.13329530500924508,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.13332406746174535,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.19991218685268014,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "six",
      "scenario": "worker",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 15,
      "min": 0.9951158658481356,
      "max": 2.0027498275847693,
      "median": 1.0041221594414589,
      "mean": 1.2016079719228092,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.007077235270866,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.9969913920371376,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.0003091425395745,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.0041221594414589,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.9951158658481356,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.0059947255877617,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.0034655938616002,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.0050145058065185,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.9997341996685999,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk4",
          "role": "worker",
          "value": 2.0001305425201186,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.9984669887318457,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.0044532565708995,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk4",
          "role": "worker",
          "value": 2.0027498275847693,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.9997588691581066,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk6",
          "role": "worker",
          "value": 2.0007352742147444,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "six",
      "scenario": "follower",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 10,
      "min": 33.017578125,
      "max": 33.896484375,
      "median": 33.6318359375,
      "mean": 33.5568359375,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk2",
          "role": "follower",
          "value": 33.705078125,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk3",
          "role": "follower",
          "value": 33.513671875,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk2",
          "role": "follower",
          "value": 33.255859375,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk3",
          "role": "follower",
          "value": 33.412109375,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk2",
          "role": "follower",
          "value": 33.6484375,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk3",
          "role": "follower",
          "value": 33.896484375,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk2",
          "role": "follower",
          "value": 33.62890625,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk3",
          "role": "follower",
          "value": 33.85546875,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk2",
          "role": "follower",
          "value": 33.634765625,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk3",
          "role": "follower",
          "value": 33.017578125,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk3-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "six",
      "scenario": "follower",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 10,
      "min": 33.7744140625,
      "max": 34.486328125,
      "median": 34.22705078125,
      "mean": 34.1908203125,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk2",
          "role": "follower",
          "value": 34.2099609375,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk3",
          "role": "follower",
          "value": 34.2060546875,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk2",
          "role": "follower",
          "value": 33.9072265625,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk3",
          "role": "follower",
          "value": 34.0341796875,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk2",
          "role": "follower",
          "value": 34.244140625,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk3",
          "role": "follower",
          "value": 34.4755859375,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk2",
          "role": "follower",
          "value": 34.326171875,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk3",
          "role": "follower",
          "value": 34.486328125,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk2",
          "role": "follower",
          "value": 34.244140625,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk3",
          "role": "follower",
          "value": 33.7744140625,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk3-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "six",
      "scenario": "follower",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 10,
      "min": 0.33312084853576546,
      "max": 0.4664058199148566,
      "median": 0.3333681957305561,
      "mean": 0.3599539828553985,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.33334850715737,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.333422954355973,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.3333878843037421,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.33328024978826803,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.33312084853576546,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.4664058199148566,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.40014325998352096,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.39979896399616033,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.3332865442130318,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.33334479630529673,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk3-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "six",
      "scenario": "follower",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 10,
      "min": 2.006944439183184,
      "max": 4.003129598682695,
      "median": 3.986683066883101,
      "mean": 3.497316641381832,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk2",
          "role": "follower",
          "value": 3.999716384110919,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.9883451938609764,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk2",
          "role": "follower",
          "value": 4.003129598682695,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.9850209399052257,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk2",
          "role": "follower",
          "value": 2.982257215772139,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk3",
          "role": "follower",
          "value": 2.006944439183184,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk2",
          "role": "follower",
          "value": 2.997541781930558,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk3",
          "role": "follower",
          "value": 4.000938143976938,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk2",
          "role": "follower",
          "value": 3.0110299960484346,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.998242720347252,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk3-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "six",
      "scenario": "leader",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 36.421875,
      "max": 37.18359375,
      "median": 36.46875,
      "mean": 36.634765625,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk1",
          "role": "leader",
          "value": 37.18359375,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk1",
          "role": "leader",
          "value": 36.46875,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk1",
          "role": "leader",
          "value": 36.421875,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk1",
          "role": "leader",
          "value": 36.4609375,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk1",
          "role": "leader",
          "value": 36.638671875,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk1-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "six",
      "scenario": "leader",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 38.1953125,
      "max": 38.9375,
      "median": 38.404296875,
      "mean": 38.4802734375,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk1",
          "role": "leader",
          "value": 38.9375,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk1",
          "role": "leader",
          "value": 38.404296875,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk1",
          "role": "leader",
          "value": 38.1953125,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk1",
          "role": "leader",
          "value": 38.306640625,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk1",
          "role": "leader",
          "value": 38.5576171875,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk1-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "six",
      "scenario": "leader",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 0.5332396516583714,
      "max": 0.6667202932022499,
      "median": 0.6665907199861665,
      "mean": 0.6266638404625416,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6667202932022499,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.5332396516583714,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6667174839621899,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6665907199861665,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6000510535037308,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk1-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "six",
      "scenario": "leader",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 4.983029113376497,
      "max": 7.014598178473596,
      "median": 6.946084947082353,
      "mean": 6.3865697375273625,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk1",
          "role": "leader",
          "value": 7.014598178473596,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk1",
          "role": "leader",
          "value": 6.015113067824719,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk1",
          "role": "leader",
          "value": 6.974023380879648,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk1",
          "role": "leader",
          "value": 6.946084947082353,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk1",
          "role": "leader",
          "value": 4.983029113376497,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk1-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "six",
      "scenario": "cgroup",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "cgroup v2 memory.current",
      "status": "recorded",
      "n": 30,
      "min": 3.671875,
      "max": 41.88671875,
      "median": 17.255859375,
      "mean": 20.213606770833334,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk1",
          "role": "leader",
          "value": 37.205078125,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk1-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk2",
          "role": "follower",
          "value": 29.533203125,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk3",
          "role": "follower",
          "value": 28.3125,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk3-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk4",
          "role": "worker",
          "value": 5.8828125,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk5",
          "role": "worker",
          "value": 6.16796875,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk6",
          "role": "worker",
          "value": 8.640625,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk1",
          "role": "leader",
          "value": 41.88671875,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk2",
          "role": "follower",
          "value": 37.173828125,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk3",
          "role": "follower",
          "value": 32.5390625,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk4",
          "role": "worker",
          "value": 8.42578125,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk5",
          "role": "worker",
          "value": 3.87109375,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk6",
          "role": "worker",
          "value": 4.783203125,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk1",
          "role": "leader",
          "value": 34.921875,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk2",
          "role": "follower",
          "value": 32.3828125,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk3",
          "role": "follower",
          "value": 22.71875,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk4",
          "role": "worker",
          "value": 8.26953125,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk5",
          "role": "worker",
          "value": 11.79296875,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk6",
          "role": "worker",
          "value": 7.51171875,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk1",
          "role": "leader",
          "value": 40.95703125,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk2",
          "role": "follower",
          "value": 29.34375,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk3",
          "role": "follower",
          "value": 27.80078125,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk4",
          "role": "worker",
          "value": 3.95703125,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk5",
          "role": "worker",
          "value": 3.671875,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk6",
          "role": "worker",
          "value": 8.5390625,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk1",
          "role": "leader",
          "value": 30.3359375,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk2",
          "role": "follower",
          "value": 31.76953125,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk3",
          "role": "follower",
          "value": 40.58984375,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk4",
          "role": "worker",
          "value": 6.33984375,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk5",
          "role": "worker",
          "value": 10.447265625,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk6",
          "role": "worker",
          "value": 10.63671875,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "six",
      "scenario": "cgroup",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "cgroup v2 memory.current",
      "status": "recorded",
      "n": 30,
      "min": 4.44921875,
      "max": 44.80859375,
      "median": 18.66015625,
      "mean": 21.711458333333333,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk1",
          "role": "leader",
          "value": 40.0390625,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk1-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk2",
          "role": "follower",
          "value": 31.0625,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk3",
          "role": "follower",
          "value": 30.43359375,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk3-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk4",
          "role": "worker",
          "value": 6.62890625,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk5",
          "role": "worker",
          "value": 6.91015625,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk6",
          "role": "worker",
          "value": 9.39453125,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk1",
          "role": "leader",
          "value": 44.80859375,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk2",
          "role": "follower",
          "value": 38.89453125,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk3",
          "role": "follower",
          "value": 34.6328125,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk4",
          "role": "worker",
          "value": 9.16796875,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk5",
          "role": "worker",
          "value": 4.640625,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk6",
          "role": "worker",
          "value": 5.55078125,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk1",
          "role": "leader",
          "value": 38.17578125,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk2",
          "role": "follower",
          "value": 34.12109375,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk3",
          "role": "follower",
          "value": 24.7578125,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk4",
          "role": "worker",
          "value": 9.01953125,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk5",
          "role": "worker",
          "value": 12.5625,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk6",
          "role": "worker",
          "value": 8.2890625,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk1",
          "role": "leader",
          "value": 43.83203125,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk2",
          "role": "follower",
          "value": 31.078125,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk3",
          "role": "follower",
          "value": 29.46875,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk4",
          "role": "worker",
          "value": 4.7265625,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk5",
          "role": "worker",
          "value": 4.44921875,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk6",
          "role": "worker",
          "value": 9.32421875,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk1",
          "role": "leader",
          "value": 33.46484375,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk2",
          "role": "follower",
          "value": 33.86328125,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk3",
          "role": "follower",
          "value": 42.3828125,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk4",
          "role": "worker",
          "value": 7.08203125,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk5",
          "role": "worker",
          "value": 11.19921875,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk6",
          "role": "worker",
          "value": 11.3828125,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "six",
      "scenario": "cgroup",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "cgroup v2 usage_usec",
      "status": "recorded",
      "n": 30,
      "min": 0.10431411009439118,
      "max": 0.7468702598841244,
      "median": 0.24041600328903107,
      "mean": 0.29812716694276997,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6772544738348455,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk1-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.33789538079499654,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.3548420449438007,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk3-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.1502653472653913,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.15769128176062464,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.14990967425667504,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.5793448850398834,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.3040097439388964,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.31159037113204757,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.1263765389734454,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.10431411009439118,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.10908583044399955,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.7468702598841244,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.4107646559124817,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.42040488019068273,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.1768222626391657,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.14950079117593953,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.15086180238244495,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6973338839919285,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.371966505426348,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.373978614238075,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.15548333520997468,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.14215892484666362,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.14606364693168097,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.5891434587978185,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.33221336154066583,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.31839761563896724,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.14554514353959472,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.11981167322449746,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.13391451023304868,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "six",
      "scenario": "cgroup",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "cgroup v2 usage_usec",
      "status": "recorded",
      "n": 30,
      "min": 0.36534598600437507,
      "max": 7.077438184727549,
      "median": 1.9631367246702753,
      "mean": 2.5111992207231033,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk1",
          "role": "leader",
          "value": 7.054581388090895,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk1-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk2",
          "role": "follower",
          "value": 3.347462634772031,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.3141154388387783,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk3-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.37553297149545073,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.37340700282450556,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202558.089891Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.3929214311895448,
          "raw": "raw/trials/six/spec12/round-01/20261204T202558.089891Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk1",
          "role": "leader",
          "value": 7.037782541239385,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk2",
          "role": "follower",
          "value": 3.431582770230773,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.4407667050376696,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.36534598600437507,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.37108643346412423,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203755.969154Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.42614834348709557,
          "raw": "raw/trials/six/spec12/round-02/20261204T203755.969154Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk1",
          "role": "leader",
          "value": 7.077438184727549,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk2",
          "role": "follower",
          "value": 3.3969897859121843,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.4495649828938144,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.6620081363810453,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.46858829213450687,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204954.816570Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.4859279930773422,
          "raw": "raw/trials/six/spec12/round-03/20261204T204954.816570Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk1",
          "role": "leader",
          "value": 6.979326925043391,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk2",
          "role": "follower",
          "value": 3.3358643310511202,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.2649655723923803,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.5289345219694453,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.3988875619983724,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211645.352366Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.4767569318806163,
          "raw": "raw/trials/six/spec12/round-04/20261204T211645.352366Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk1",
          "role": "leader",
          "value": 6.747719043587649,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk2",
          "role": "follower",
          "value": 3.362015725921147,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.2642653129595054,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.5250852031096903,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.527337783314233,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212841.356387Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.4535666866644826,
          "raw": "raw/trials/six/spec12/round-05/20261204T212841.356387Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "single",
      "scenario": "single-shim",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 0.69140625,
      "max": 1.205078125,
      "median": 1.201171875,
      "mean": 1.065625,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202430.920003Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.69140625,
          "raw": "raw/trials/single/spec12/round-01/20261204T202430.920003Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203628.203870Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.201171875,
          "raw": "raw/trials/single/spec12/round-02/20261204T203628.203870Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204827.552927Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.205078125,
          "raw": "raw/trials/single/spec12/round-03/20261204T204827.552927Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211517.482484Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.029296875,
          "raw": "raw/trials/single/spec12/round-04/20261204T211517.482484Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212713.614143Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.201171875,
          "raw": "raw/trials/single/spec12/round-05/20261204T212713.614143Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "single",
      "scenario": "single-shim",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 0.69140625,
      "max": 1.205078125,
      "median": 1.201171875,
      "mean": 1.065625,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202430.920003Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.69140625,
          "raw": "raw/trials/single/spec12/round-01/20261204T202430.920003Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203628.203870Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.201171875,
          "raw": "raw/trials/single/spec12/round-02/20261204T203628.203870Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204827.552927Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.205078125,
          "raw": "raw/trials/single/spec12/round-03/20261204T204827.552927Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211517.482484Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.029296875,
          "raw": "raw/trials/single/spec12/round-04/20261204T211517.482484Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212713.614143Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.201171875,
          "raw": "raw/trials/single/spec12/round-05/20261204T212713.614143Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "single",
      "scenario": "single-shim",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 0.0,
      "max": 0.0,
      "median": 0.0,
      "mean": 0.0,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202430.920003Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec12/round-01/20261204T202430.920003Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203628.203870Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec12/round-02/20261204T203628.203870Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204827.552927Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec12/round-03/20261204T204827.552927Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211517.482484Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec12/round-04/20261204T211517.482484Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212713.614143Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec12/round-05/20261204T212713.614143Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "single",
      "scenario": "single-shim",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 0.0,
      "max": 0.0,
      "median": 0.0,
      "mean": 0.0,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202430.920003Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec12/round-01/20261204T202430.920003Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203628.203870Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec12/round-02/20261204T203628.203870Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204827.552927Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec12/round-03/20261204T204827.552927Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211517.482484Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec12/round-04/20261204T211517.482484Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212713.614143Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec12/round-05/20261204T212713.614143Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "single",
      "scenario": "single",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 28.5703125,
      "max": 29.404296875,
      "median": 28.763671875,
      "mean": 28.93515625,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202430.920003Z",
          "node": "kubecrun",
          "role": "single",
          "value": 28.5703125,
          "raw": "raw/trials/single/spec12/round-01/20261204T202430.920003Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203628.203870Z",
          "node": "kubecrun",
          "role": "single",
          "value": 29.306640625,
          "raw": "raw/trials/single/spec12/round-02/20261204T203628.203870Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204827.552927Z",
          "node": "kubecrun",
          "role": "single",
          "value": 29.404296875,
          "raw": "raw/trials/single/spec12/round-03/20261204T204827.552927Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211517.482484Z",
          "node": "kubecrun",
          "role": "single",
          "value": 28.763671875,
          "raw": "raw/trials/single/spec12/round-04/20261204T211517.482484Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212713.614143Z",
          "node": "kubecrun",
          "role": "single",
          "value": 28.630859375,
          "raw": "raw/trials/single/spec12/round-05/20261204T212713.614143Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "single",
      "scenario": "single",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 28.6484375,
      "max": 29.7685546875,
      "median": 29.078125,
      "mean": 29.2291015625,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202430.920003Z",
          "node": "kubecrun",
          "role": "single",
          "value": 28.6484375,
          "raw": "raw/trials/single/spec12/round-01/20261204T202430.920003Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203628.203870Z",
          "node": "kubecrun",
          "role": "single",
          "value": 29.6982421875,
          "raw": "raw/trials/single/spec12/round-02/20261204T203628.203870Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204827.552927Z",
          "node": "kubecrun",
          "role": "single",
          "value": 29.7685546875,
          "raw": "raw/trials/single/spec12/round-03/20261204T204827.552927Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211517.482484Z",
          "node": "kubecrun",
          "role": "single",
          "value": 29.078125,
          "raw": "raw/trials/single/spec12/round-04/20261204T211517.482484Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212713.614143Z",
          "node": "kubecrun",
          "role": "single",
          "value": 28.9521484375,
          "raw": "raw/trials/single/spec12/round-05/20261204T212713.614143Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "single",
      "scenario": "single",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 0.06664748202456877,
      "max": 0.13334326526421372,
      "median": 0.06667816604986179,
      "mean": 0.09332494482068038,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202430.920003Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.06667816604986179,
          "raw": "raw/trials/single/spec12/round-01/20261204T202430.920003Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203628.203870Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.06665317860946754,
          "raw": "raw/trials/single/spec12/round-02/20261204T203628.203870Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204827.552927Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.13334326526421372,
          "raw": "raw/trials/single/spec12/round-03/20261204T204827.552927Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211517.482484Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.13330263215529006,
          "raw": "raw/trials/single/spec12/round-04/20261204T211517.482484Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212713.614143Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.06664748202456877,
          "raw": "raw/trials/single/spec12/round-05/20261204T212713.614143Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "single",
      "scenario": "single",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 1.0024123936375795,
      "max": 1.9878199354938915,
      "median": 1.0043712607584383,
      "mean": 1.3960401141585688,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202430.920003Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.0024123936375795,
          "raw": "raw/trials/single/spec12/round-01/20261204T202430.920003Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203628.203870Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.982904851802822,
          "raw": "raw/trials/single/spec12/round-02/20261204T203628.203870Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204827.552927Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.002692129100113,
          "raw": "raw/trials/single/spec12/round-03/20261204T204827.552927Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211517.482484Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.9878199354938915,
          "raw": "raw/trials/single/spec12/round-04/20261204T211517.482484Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212713.614143Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.0043712607584383,
          "raw": "raw/trials/single/spec12/round-05/20261204T212713.614143Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "single",
      "scenario": "single-cgroup",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "cgroup v2 memory.current",
      "status": "recorded",
      "n": 5,
      "min": 4.98046875,
      "max": 20.49609375,
      "median": 8.4453125,
      "mean": 11.22578125,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202430.920003Z",
          "node": "kubecrun",
          "role": "single",
          "value": 15.48828125,
          "raw": "raw/trials/single/spec12/round-01/20261204T202430.920003Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203628.203870Z",
          "node": "kubecrun",
          "role": "single",
          "value": 6.71875,
          "raw": "raw/trials/single/spec12/round-02/20261204T203628.203870Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204827.552927Z",
          "node": "kubecrun",
          "role": "single",
          "value": 4.98046875,
          "raw": "raw/trials/single/spec12/round-03/20261204T204827.552927Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211517.482484Z",
          "node": "kubecrun",
          "role": "single",
          "value": 8.4453125,
          "raw": "raw/trials/single/spec12/round-04/20261204T211517.482484Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212713.614143Z",
          "node": "kubecrun",
          "role": "single",
          "value": 20.49609375,
          "raw": "raw/trials/single/spec12/round-05/20261204T212713.614143Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "single",
      "scenario": "single-cgroup",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "cgroup v2 memory.current",
      "status": "recorded",
      "n": 5,
      "min": 6.16796875,
      "max": 21.84765625,
      "median": 9.7265625,
      "mean": 12.4875,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202430.920003Z",
          "node": "kubecrun",
          "role": "single",
          "value": 16.765625,
          "raw": "raw/trials/single/spec12/round-01/20261204T202430.920003Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203628.203870Z",
          "node": "kubecrun",
          "role": "single",
          "value": 7.9296875,
          "raw": "raw/trials/single/spec12/round-02/20261204T203628.203870Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204827.552927Z",
          "node": "kubecrun",
          "role": "single",
          "value": 6.16796875,
          "raw": "raw/trials/single/spec12/round-03/20261204T204827.552927Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211517.482484Z",
          "node": "kubecrun",
          "role": "single",
          "value": 9.7265625,
          "raw": "raw/trials/single/spec12/round-04/20261204T211517.482484Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212713.614143Z",
          "node": "kubecrun",
          "role": "single",
          "value": 21.84765625,
          "raw": "raw/trials/single/spec12/round-05/20261204T212713.614143Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "single",
      "scenario": "single-cgroup",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "cgroup v2 usage_usec",
      "status": "recorded",
      "n": 5,
      "min": 0.09895706623459989,
      "max": 0.15855681581710976,
      "median": 0.12405095829232986,
      "mean": 0.12344426136969754,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202430.920003Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.09895706623459989,
          "raw": "raw/trials/single/spec12/round-01/20261204T202430.920003Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203628.203870Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.10024638062863916,
          "raw": "raw/trials/single/spec12/round-02/20261204T203628.203870Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204827.552927Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.13541008587580902,
          "raw": "raw/trials/single/spec12/round-03/20261204T204827.552927Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211517.482484Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.15855681581710976,
          "raw": "raw/trials/single/spec12/round-04/20261204T211517.482484Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212713.614143Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.12405095829232986,
          "raw": "raw/trials/single/spec12/round-05/20261204T212713.614143Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "single",
      "scenario": "single-cgroup",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "cgroup v2 usage_usec",
      "status": "recorded",
      "n": 5,
      "min": 1.6428058808586048,
      "max": 1.9650593972324863,
      "median": 1.8317723053712398,
      "mean": 1.8058744235816604,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202430.920003Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.6428058808586048,
          "raw": "raw/trials/single/spec12/round-01/20261204T202430.920003Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203628.203870Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.6934998886822004,
          "raw": "raw/trials/single/spec12/round-02/20261204T203628.203870Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T204827.552927Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.8962346457637707,
          "raw": "raw/trials/single/spec12/round-03/20261204T204827.552927Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T211517.482484Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.9650593972324863,
          "raw": "raw/trials/single/spec12/round-04/20261204T211517.482484Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T212713.614143Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.8317723053712398,
          "raw": "raw/trials/single/spec12/round-05/20261204T212713.614143Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 12",
      "fixture": "binary",
      "scenario": "size",
      "metric": "size",
      "phase": "stripped",
      "unit": "MiB",
      "accounting": "file size",
      "status": "recorded",
      "n": 1,
      "min": 46.711700439453125,
      "max": 46.711700439453125,
      "median": 46.711700439453125,
      "mean": 46.711700439453125,
      "bytes": 48980768,
      "observations": []
    },
    {
      "build": "Spec 12",
      "fixture": "binary",
      "scenario": "size",
      "metric": "size",
      "phase": "unstripped",
      "unit": "MiB",
      "accounting": "file size",
      "status": "recorded",
      "n": 1,
      "min": 753.9306182861328,
      "max": 753.9306182861328,
      "median": 753.9306182861328,
      "mean": 753.9306182861328,
      "bytes": 790553552,
      "observations": []
    },
    {
      "build": "Spec 13",
      "fixture": "six",
      "scenario": "shim",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 30,
      "min": 0.501953125,
      "max": 1.20703125,
      "median": 1.201171875,
      "mean": 1.1475260416666666,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.203125,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk1-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.203125,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk3-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.20703125,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.203125,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.197265625,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.693359375,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.20703125,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.203125,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.197265625,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.0625,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.203125,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.203125,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.060546875,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.060546875,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.203125,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.501953125,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "six",
      "scenario": "shim",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 30,
      "min": 0.501953125,
      "max": 1.20703125,
      "median": 1.201171875,
      "mean": 1.1475260416666666,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.203125,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk1-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.203125,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk3-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.20703125,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.203125,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.197265625,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.693359375,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.20703125,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.203125,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.197265625,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.0625,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.203125,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.203125,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.060546875,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.060546875,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.203125,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.501953125,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.201171875,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "six",
      "scenario": "shim",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 30,
      "min": 0.0,
      "max": 0.0,
      "median": 0.0,
      "mean": 0.0,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk1-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk3-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "six",
      "scenario": "shim",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 30,
      "min": 0.0,
      "max": 1.0078844715891564,
      "median": 0.0,
      "mean": 0.26751608257552395,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.0059982464364086,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk1-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk3-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.9942706822311178,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.9991345496530905,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.0078844715891564,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.0053958469060098,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.0024567930395911,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.005569743211687,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.0047721441986566,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "six",
      "scenario": "worker",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 15,
      "min": 23.59375,
      "max": 24.08203125,
      "median": 23.9296875,
      "mean": 23.90859375,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk4",
          "role": "worker",
          "value": 23.951171875,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk5",
          "role": "worker",
          "value": 23.818359375,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk6",
          "role": "worker",
          "value": 23.59375,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk4",
          "role": "worker",
          "value": 24.013671875,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk5",
          "role": "worker",
          "value": 23.927734375,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk6",
          "role": "worker",
          "value": 23.9296875,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk4",
          "role": "worker",
          "value": 23.939453125,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk5",
          "role": "worker",
          "value": 23.833984375,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk6",
          "role": "worker",
          "value": 23.955078125,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk4",
          "role": "worker",
          "value": 24.072265625,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk5",
          "role": "worker",
          "value": 24.017578125,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk6",
          "role": "worker",
          "value": 23.642578125,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk4",
          "role": "worker",
          "value": 24.08203125,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk5",
          "role": "worker",
          "value": 23.927734375,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk6",
          "role": "worker",
          "value": 23.923828125,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "six",
      "scenario": "worker",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 15,
      "min": 23.607421875,
      "max": 24.08203125,
      "median": 23.955078125,
      "mean": 23.916145833333335,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk4",
          "role": "worker",
          "value": 23.96484375,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk5",
          "role": "worker",
          "value": 23.822265625,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk6",
          "role": "worker",
          "value": 23.607421875,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk4",
          "role": "worker",
          "value": 24.041015625,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk5",
          "role": "worker",
          "value": 23.955078125,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk6",
          "role": "worker",
          "value": 23.95703125,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk4",
          "role": "worker",
          "value": 23.939453125,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk5",
          "role": "worker",
          "value": 23.833984375,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk6",
          "role": "worker",
          "value": 23.955078125,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk4",
          "role": "worker",
          "value": 24.072265625,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk5",
          "role": "worker",
          "value": 24.017578125,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk6",
          "role": "worker",
          "value": 23.642578125,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk4",
          "role": "worker",
          "value": 24.08203125,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk5",
          "role": "worker",
          "value": 23.927734375,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk6",
          "role": "worker",
          "value": 23.923828125,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "six",
      "scenario": "worker",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 15,
      "min": 0.06665904795521542,
      "max": 0.20005701120675726,
      "median": 0.19993226370879807,
      "mean": 0.1688820153304609,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.1332594120276518,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.13334362186050885,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.06665904795521542,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.19996638083885676,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.13341157773836132,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.20005251227741055,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.19996008622047232,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.20000668150320497,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.2000016779607443,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.13333245273470484,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.19986886533125284,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.19993226370879807,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.20002133574249342,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.20005701120675726,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.13335730285048086,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "six",
      "scenario": "worker",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 15,
      "min": 1.0011829306716253,
      "max": 2.013144113851521,
      "median": 1.005878937911179,
      "mean": 1.1392918380481676,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.0046481927328907,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.002945452209941,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.0052790874148825,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.0063226051759304,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.009173432927287,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.0011829306716253,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.0059319080345825,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.0045554722191963,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.0073912243762928,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk4",
          "role": "worker",
          "value": 2.013144113851521,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.0079073557361036,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.005878937911179,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk4",
          "role": "worker",
          "value": 2.0058299427226935,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.003616716499766,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.0055701982386218,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "six",
      "scenario": "follower",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 10,
      "min": 33.609375,
      "max": 34.20703125,
      "median": 34.09765625,
      "mean": 34.05,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk2",
          "role": "follower",
          "value": 34.1484375,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk3",
          "role": "follower",
          "value": 34.05859375,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk2",
          "role": "follower",
          "value": 34.20703125,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk3",
          "role": "follower",
          "value": 34.13671875,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk2",
          "role": "follower",
          "value": 34.005859375,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk3",
          "role": "follower",
          "value": 33.609375,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk2",
          "role": "follower",
          "value": 34.20703125,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk3",
          "role": "follower",
          "value": 33.951171875,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk2",
          "role": "follower",
          "value": 34.16796875,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk3",
          "role": "follower",
          "value": 34.0078125,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk3-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "six",
      "scenario": "follower",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 10,
      "min": 34.2041015625,
      "max": 34.974609375,
      "median": 34.66015625,
      "mean": 34.7009765625,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk2",
          "role": "follower",
          "value": 34.958984375,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk3",
          "role": "follower",
          "value": 34.6416015625,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk2",
          "role": "follower",
          "value": 34.8876953125,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk3",
          "role": "follower",
          "value": 34.6708984375,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk2",
          "role": "follower",
          "value": 34.6494140625,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk3",
          "role": "follower",
          "value": 34.2041015625,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk2",
          "role": "follower",
          "value": 34.974609375,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk3",
          "role": "follower",
          "value": 34.6142578125,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk2",
          "role": "follower",
          "value": 34.8134765625,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk3",
          "role": "follower",
          "value": 34.5947265625,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk3-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "six",
      "scenario": "follower",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 10,
      "min": 0.26656591127418433,
      "max": 0.46668987770552295,
      "median": 0.3334651621892223,
      "mean": 0.3732790149788606,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.33323610927693603,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.33312369614844,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.3334867428153732,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.26656591127418433,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.46649526193937607,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.4663767643825837,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.4000067867284806,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.46668987770552295,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.3334435815630713,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.3333654179546382,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk3-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "six",
      "scenario": "follower",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 10,
      "min": 2.9981132064101494,
      "max": 4.04070672607152,
      "median": 3.9863135960952443,
      "mean": 3.609680851782774,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk2",
          "role": "follower",
          "value": 3.971499002076978,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.028389057828694,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk2",
          "role": "follower",
          "value": 3.0183725925007447,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk3",
          "role": "follower",
          "value": 4.006179459705365,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk2",
          "role": "follower",
          "value": 4.0069726452953125,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk3",
          "role": "follower",
          "value": 4.00112819011351,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk2",
          "role": "follower",
          "value": 4.04070672607152,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.012934310061825,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk2",
          "role": "follower",
          "value": 4.012513327763644,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk3",
          "role": "follower",
          "value": 2.9981132064101494,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk3-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "six",
      "scenario": "leader",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 37.001953125,
      "max": 38.1328125,
      "median": 37.537109375,
      "mean": 37.55234375,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk1",
          "role": "leader",
          "value": 38.1328125,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk1",
          "role": "leader",
          "value": 37.6171875,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk1",
          "role": "leader",
          "value": 37.537109375,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk1",
          "role": "leader",
          "value": 37.001953125,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk1",
          "role": "leader",
          "value": 37.47265625,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk1-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "six",
      "scenario": "leader",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 38.853515625,
      "max": 39.869140625,
      "median": 39.361328125,
      "mean": 39.371484375,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk1",
          "role": "leader",
          "value": 39.869140625,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk1",
          "role": "leader",
          "value": 39.361328125,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk1",
          "role": "leader",
          "value": 39.568359375,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk1",
          "role": "leader",
          "value": 38.853515625,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk1",
          "role": "leader",
          "value": 39.205078125,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk1-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "six",
      "scenario": "leader",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 0.6000494145493277,
      "max": 0.9331675256389311,
      "median": 0.6667805085032933,
      "mean": 0.7198973527988204,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6665324070883424,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6667805085032933,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.9331675256389311,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.7329569082142077,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6000494145493277,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk1-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "six",
      "scenario": "leader",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 6.950182123168085,
      "max": 8.074939557311021,
      "median": 7.024203403028868,
      "mean": 7.418998763944074,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk1",
          "role": "leader",
          "value": 8.03885090627297,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk1",
          "role": "leader",
          "value": 7.00681782993943,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk1",
          "role": "leader",
          "value": 6.950182123168085,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk1",
          "role": "leader",
          "value": 8.074939557311021,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk1",
          "role": "leader",
          "value": 7.024203403028868,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk1-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "six",
      "scenario": "cgroup",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "cgroup v2 memory.current",
      "status": "recorded",
      "n": 30,
      "min": 3.3984375,
      "max": 46.458984375,
      "median": 18.734375,
      "mean": 19.765950520833332,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk1",
          "role": "leader",
          "value": 31.423828125,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk1-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk2",
          "role": "follower",
          "value": 28.455078125,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk3",
          "role": "follower",
          "value": 26.91796875,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk3-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk4",
          "role": "worker",
          "value": 5.970703125,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk5",
          "role": "worker",
          "value": 8.0546875,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk6",
          "role": "worker",
          "value": 12.599609375,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk1",
          "role": "leader",
          "value": 26.849609375,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk2",
          "role": "follower",
          "value": 27.296875,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk3",
          "role": "follower",
          "value": 31.7265625,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk4",
          "role": "worker",
          "value": 5.19921875,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk5",
          "role": "worker",
          "value": 6.21875,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk6",
          "role": "worker",
          "value": 5.82421875,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk1",
          "role": "leader",
          "value": 39.908203125,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk2",
          "role": "follower",
          "value": 28.78125,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk3",
          "role": "follower",
          "value": 41.369140625,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk4",
          "role": "worker",
          "value": 6.74609375,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk5",
          "role": "worker",
          "value": 10.57421875,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk6",
          "role": "worker",
          "value": 6.80859375,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk1",
          "role": "leader",
          "value": 46.458984375,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk2",
          "role": "follower",
          "value": 24.84765625,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk3",
          "role": "follower",
          "value": 33.09375,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk4",
          "role": "worker",
          "value": 3.3984375,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk5",
          "role": "worker",
          "value": 6.203125,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk6",
          "role": "worker",
          "value": 12.62109375,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk1",
          "role": "leader",
          "value": 33.306640625,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk2",
          "role": "follower",
          "value": 31.25,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk3",
          "role": "follower",
          "value": 34.85546875,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk4",
          "role": "worker",
          "value": 3.66015625,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk5",
          "role": "worker",
          "value": 5.546875,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk6",
          "role": "worker",
          "value": 7.01171875,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "six",
      "scenario": "cgroup",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "cgroup v2 memory.current",
      "status": "recorded",
      "n": 30,
      "min": 4.12890625,
      "max": 49.37109375,
      "median": 19.9921875,
      "mean": 21.203645833333333,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk1",
          "role": "leader",
          "value": 34.0,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk1-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk2",
          "role": "follower",
          "value": 30.2578125,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk3",
          "role": "follower",
          "value": 28.49609375,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk3-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk4",
          "role": "worker",
          "value": 6.70703125,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk5",
          "role": "worker",
          "value": 8.78125,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk6",
          "role": "worker",
          "value": 13.34765625,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk1",
          "role": "leader",
          "value": 29.3671875,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk2",
          "role": "follower",
          "value": 29.21484375,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk3",
          "role": "follower",
          "value": 33.63671875,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk4",
          "role": "worker",
          "value": 5.95703125,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk5",
          "role": "worker",
          "value": 6.97265625,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk6",
          "role": "worker",
          "value": 6.57421875,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk1",
          "role": "leader",
          "value": 42.98828125,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk2",
          "role": "follower",
          "value": 30.8828125,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk3",
          "role": "follower",
          "value": 42.9921875,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk4",
          "role": "worker",
          "value": 7.48046875,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk5",
          "role": "worker",
          "value": 11.30078125,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk6",
          "role": "worker",
          "value": 7.53515625,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk1",
          "role": "leader",
          "value": 49.37109375,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk2",
          "role": "follower",
          "value": 26.63671875,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk3",
          "role": "follower",
          "value": 34.77734375,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk4",
          "role": "worker",
          "value": 4.12890625,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk5",
          "role": "worker",
          "value": 6.9375,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk6",
          "role": "worker",
          "value": 13.34375,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk1",
          "role": "leader",
          "value": 35.984375,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk2",
          "role": "follower",
          "value": 33.45703125,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk3",
          "role": "follower",
          "value": 36.5625,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk4",
          "role": "worker",
          "value": 4.39453125,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk5",
          "role": "worker",
          "value": 6.28125,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk6",
          "role": "worker",
          "value": 7.7421875,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "six",
      "scenario": "cgroup",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "cgroup v2 usage_usec",
      "status": "recorded",
      "n": 30,
      "min": 0.11472728627610382,
      "max": 0.9060123506428381,
      "median": 0.25991893696421176,
      "mean": 0.3300099399807363,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6902542954566164,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk1-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.3511175589007364,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.3798476257702202,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk3-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.14408673925489848,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.14273101283948866,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.1573553486030815,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6793093142580702,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.33400698213416524,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.32347773333122265,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.13818343470567798,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.11472728627610382,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.1339951727234096,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.9060123506428381,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.5065272196318023,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.4714669336395593,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.18031734041741457,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.17346579486772967,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.16931475383896744,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.7824115097848062,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.4344607046253604,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.43938185286149695,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.16351225341120526,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.16303303345070294,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.19636014059720086,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6320653844233929,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.33027586753822213,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.33679908175957096,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.137094623517905,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.14214050646240103,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.14656634369782098,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "six",
      "scenario": "cgroup",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "cgroup v2 usage_usec",
      "status": "recorded",
      "n": 30,
      "min": 0.336893995902048,
      "max": 7.643237083693072,
      "median": 1.9272081087346915,
      "mean": 2.650581133328762,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk1",
          "role": "leader",
          "value": 7.581239318433381,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk1-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk2",
          "role": "follower",
          "value": 3.3685261660866406,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.5444265532827037,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk3-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.6566286715123177,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.5520020697772154,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T202857.061011Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.5494575998244424,
          "raw": "raw/trials/six/spec13/round-01/20261204T202857.061011Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk1",
          "role": "leader",
          "value": 7.643237083693072,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk2",
          "role": "follower",
          "value": 3.6003148283348883,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.51702494767534,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.5637419234195562,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.4233482551129969,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204055.512077Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.3740419428989192,
          "raw": "raw/trials/six/spec13/round-02/20261204T204055.512077Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk1",
          "role": "leader",
          "value": 7.542039775113871,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk2",
          "role": "follower",
          "value": 3.861118841006563,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.780365942223997,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.5885199200637139,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.6289770048046645,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205254.065205Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.5901067568846232,
          "raw": "raw/trials/six/spec13/round-03/20261204T205254.065205Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk1",
          "role": "leader",
          "value": 7.09080629876374,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk2",
          "role": "follower",
          "value": 3.261860504621235,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.2722475230144794,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.3696033565164673,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.336893995902048,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210449.946130Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.47273615284240206,
          "raw": "raw/trials/six/spec13/round-04/20261204T210449.946130Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk1",
          "role": "leader",
          "value": 7.053604711558688,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk2",
          "role": "follower",
          "value": 3.342022350694339,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.1977875459570653,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.5902154606461526,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.5889962539247954,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213140.075042Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.5755422452725507,
          "raw": "raw/trials/six/spec13/round-05/20261204T213140.075042Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "single",
      "scenario": "single-shim",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 1.0625,
      "max": 1.203125,
      "median": 1.203125,
      "mean": 1.17421875,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202729.722341Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.203125,
          "raw": "raw/trials/single/spec13/round-01/20261204T202729.722341Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203927.369339Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.203125,
          "raw": "raw/trials/single/spec13/round-02/20261204T203927.369339Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205126.344736Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.203125,
          "raw": "raw/trials/single/spec13/round-03/20261204T205126.344736Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210322.844022Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.19921875,
          "raw": "raw/trials/single/spec13/round-04/20261204T210322.844022Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213012.247408Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.0625,
          "raw": "raw/trials/single/spec13/round-05/20261204T213012.247408Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "single",
      "scenario": "single-shim",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 1.0625,
      "max": 1.203125,
      "median": 1.203125,
      "mean": 1.17421875,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202729.722341Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.203125,
          "raw": "raw/trials/single/spec13/round-01/20261204T202729.722341Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203927.369339Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.203125,
          "raw": "raw/trials/single/spec13/round-02/20261204T203927.369339Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205126.344736Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.203125,
          "raw": "raw/trials/single/spec13/round-03/20261204T205126.344736Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210322.844022Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.19921875,
          "raw": "raw/trials/single/spec13/round-04/20261204T210322.844022Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213012.247408Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.0625,
          "raw": "raw/trials/single/spec13/round-05/20261204T213012.247408Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "single",
      "scenario": "single-shim",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 0.0,
      "max": 0.0,
      "median": 0.0,
      "mean": 0.0,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202729.722341Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec13/round-01/20261204T202729.722341Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203927.369339Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec13/round-02/20261204T203927.369339Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205126.344736Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec13/round-03/20261204T205126.344736Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210322.844022Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec13/round-04/20261204T210322.844022Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213012.247408Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec13/round-05/20261204T213012.247408Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "single",
      "scenario": "single-shim",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 0.0,
      "max": 1.0005155856916186,
      "median": 0.0,
      "mean": 0.2001031171383237,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202729.722341Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec13/round-01/20261204T202729.722341Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203927.369339Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec13/round-02/20261204T203927.369339Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205126.344736Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec13/round-03/20261204T205126.344736Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210322.844022Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec13/round-04/20261204T210322.844022Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213012.247408Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.0005155856916186,
          "raw": "raw/trials/single/spec13/round-05/20261204T213012.247408Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "single",
      "scenario": "single",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 29.7734375,
      "max": 30.234375,
      "median": 29.9140625,
      "mean": 30.00078125,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202729.722341Z",
          "node": "kubecrun",
          "role": "single",
          "value": 29.7734375,
          "raw": "raw/trials/single/spec13/round-01/20261204T202729.722341Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203927.369339Z",
          "node": "kubecrun",
          "role": "single",
          "value": 30.234375,
          "raw": "raw/trials/single/spec13/round-02/20261204T203927.369339Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205126.344736Z",
          "node": "kubecrun",
          "role": "single",
          "value": 29.90234375,
          "raw": "raw/trials/single/spec13/round-03/20261204T205126.344736Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210322.844022Z",
          "node": "kubecrun",
          "role": "single",
          "value": 30.1796875,
          "raw": "raw/trials/single/spec13/round-04/20261204T210322.844022Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213012.247408Z",
          "node": "kubecrun",
          "role": "single",
          "value": 29.9140625,
          "raw": "raw/trials/single/spec13/round-05/20261204T213012.247408Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "single",
      "scenario": "single",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 30.005859375,
      "max": 30.626953125,
      "median": 30.275390625,
      "mean": 30.308203125,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202729.722341Z",
          "node": "kubecrun",
          "role": "single",
          "value": 30.005859375,
          "raw": "raw/trials/single/spec13/round-01/20261204T202729.722341Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203927.369339Z",
          "node": "kubecrun",
          "role": "single",
          "value": 30.626953125,
          "raw": "raw/trials/single/spec13/round-02/20261204T203927.369339Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205126.344736Z",
          "node": "kubecrun",
          "role": "single",
          "value": 30.275390625,
          "raw": "raw/trials/single/spec13/round-03/20261204T205126.344736Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210322.844022Z",
          "node": "kubecrun",
          "role": "single",
          "value": 30.447265625,
          "raw": "raw/trials/single/spec13/round-04/20261204T210322.844022Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213012.247408Z",
          "node": "kubecrun",
          "role": "single",
          "value": 30.185546875,
          "raw": "raw/trials/single/spec13/round-05/20261204T213012.247408Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "single",
      "scenario": "single",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 0.0,
      "max": 0.13334361921121118,
      "median": 0.06668167705447091,
      "mean": 0.07999127343437115,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202729.722341Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec13/round-01/20261204T202729.722341Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203927.369339Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.13326815994347094,
          "raw": "raw/trials/single/spec13/round-02/20261204T203927.369339Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205126.344736Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.06668167705447091,
          "raw": "raw/trials/single/spec13/round-03/20261204T205126.344736Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210322.844022Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.13334361921121118,
          "raw": "raw/trials/single/spec13/round-04/20261204T210322.844022Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213012.247408Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.06666291096270271,
          "raw": "raw/trials/single/spec13/round-05/20261204T213012.247408Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "single",
      "scenario": "single",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 1.0075788560105037,
      "max": 2.003883120703533,
      "median": 1.9989623186707548,
      "mean": 1.799942773778795,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202729.722341Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.9989623186707548,
          "raw": "raw/trials/single/spec13/round-01/20261204T202729.722341Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203927.369339Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.988607773162534,
          "raw": "raw/trials/single/spec13/round-02/20261204T203927.369339Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205126.344736Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.0075788560105037,
          "raw": "raw/trials/single/spec13/round-03/20261204T205126.344736Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210322.844022Z",
          "node": "kubecrun",
          "role": "single",
          "value": 2.003883120703533,
          "raw": "raw/trials/single/spec13/round-04/20261204T210322.844022Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213012.247408Z",
          "node": "kubecrun",
          "role": "single",
          "value": 2.0006818003466496,
          "raw": "raw/trials/single/spec13/round-05/20261204T213012.247408Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "single",
      "scenario": "single-cgroup",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "cgroup v2 memory.current",
      "status": "recorded",
      "n": 5,
      "min": 5.33203125,
      "max": 18.02734375,
      "median": 12.39453125,
      "mean": 11.900390625,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202729.722341Z",
          "node": "kubecrun",
          "role": "single",
          "value": 18.02734375,
          "raw": "raw/trials/single/spec13/round-01/20261204T202729.722341Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203927.369339Z",
          "node": "kubecrun",
          "role": "single",
          "value": 5.33203125,
          "raw": "raw/trials/single/spec13/round-02/20261204T203927.369339Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205126.344736Z",
          "node": "kubecrun",
          "role": "single",
          "value": 12.39453125,
          "raw": "raw/trials/single/spec13/round-03/20261204T205126.344736Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210322.844022Z",
          "node": "kubecrun",
          "role": "single",
          "value": 6.990234375,
          "raw": "raw/trials/single/spec13/round-04/20261204T210322.844022Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213012.247408Z",
          "node": "kubecrun",
          "role": "single",
          "value": 16.7578125,
          "raw": "raw/trials/single/spec13/round-05/20261204T213012.247408Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "single",
      "scenario": "single-cgroup",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "cgroup v2 memory.current",
      "status": "recorded",
      "n": 5,
      "min": 6.53125,
      "max": 19.24609375,
      "median": 13.57421875,
      "mean": 13.12890625,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202729.722341Z",
          "node": "kubecrun",
          "role": "single",
          "value": 19.24609375,
          "raw": "raw/trials/single/spec13/round-01/20261204T202729.722341Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203927.369339Z",
          "node": "kubecrun",
          "role": "single",
          "value": 6.53125,
          "raw": "raw/trials/single/spec13/round-02/20261204T203927.369339Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205126.344736Z",
          "node": "kubecrun",
          "role": "single",
          "value": 13.57421875,
          "raw": "raw/trials/single/spec13/round-03/20261204T205126.344736Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210322.844022Z",
          "node": "kubecrun",
          "role": "single",
          "value": 8.06640625,
          "raw": "raw/trials/single/spec13/round-04/20261204T210322.844022Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213012.247408Z",
          "node": "kubecrun",
          "role": "single",
          "value": 18.2265625,
          "raw": "raw/trials/single/spec13/round-05/20261204T213012.247408Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "single",
      "scenario": "single-cgroup",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "cgroup v2 usage_usec",
      "status": "recorded",
      "n": 5,
      "min": 0.06846280955869569,
      "max": 0.11080854756451651,
      "median": 0.0764238700721291,
      "mean": 0.08801820350094039,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202729.722341Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.07533579161962121,
          "raw": "raw/trials/single/spec13/round-01/20261204T202729.722341Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203927.369339Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.10905999868973944,
          "raw": "raw/trials/single/spec13/round-02/20261204T203927.369339Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205126.344736Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0764238700721291,
          "raw": "raw/trials/single/spec13/round-03/20261204T205126.344736Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210322.844022Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.11080854756451651,
          "raw": "raw/trials/single/spec13/round-04/20261204T210322.844022Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213012.247408Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.06846280955869569,
          "raw": "raw/trials/single/spec13/round-05/20261204T213012.247408Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "single",
      "scenario": "single-cgroup",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "cgroup v2 usage_usec",
      "status": "recorded",
      "n": 5,
      "min": 1.4506043543120486,
      "max": 1.9040329141359418,
      "median": 1.6681340549307448,
      "mean": 1.6872149096541242,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T202729.722341Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.6681340549307448,
          "raw": "raw/trials/single/spec13/round-01/20261204T202729.722341Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T203927.369339Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.575076786733385,
          "raw": "raw/trials/single/spec13/round-02/20261204T203927.369339Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205126.344736Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.4506043543120486,
          "raw": "raw/trials/single/spec13/round-03/20261204T205126.344736Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210322.844022Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.9040329141359418,
          "raw": "raw/trials/single/spec13/round-04/20261204T210322.844022Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T213012.247408Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.8382264381585014,
          "raw": "raw/trials/single/spec13/round-05/20261204T213012.247408Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 13",
      "fixture": "binary",
      "scenario": "size",
      "metric": "size",
      "phase": "stripped",
      "unit": "MiB",
      "accounting": "file size",
      "status": "recorded",
      "n": 1,
      "min": 47.77423858642578,
      "max": 47.77423858642578,
      "median": 47.77423858642578,
      "mean": 47.77423858642578,
      "bytes": 50094920,
      "observations": []
    },
    {
      "build": "Spec 13",
      "fixture": "binary",
      "scenario": "size",
      "metric": "size",
      "phase": "unstripped",
      "unit": "MiB",
      "accounting": "file size",
      "status": "recorded",
      "n": 1,
      "min": 768.1008148193359,
      "max": 768.1008148193359,
      "median": 768.1008148193359,
      "mean": 768.1008148193359,
      "bytes": 805412080,
      "observations": []
    },
    {
      "build": "Spec 14",
      "fixture": "six",
      "scenario": "shim",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 30,
      "min": 0.4453125,
      "max": 1.291015625,
      "median": 1.263671875,
      "mean": 1.1764973958333333,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.091796875,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk1-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.267578125,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk3-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.4453125,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.265625,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.291015625,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.267578125,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.26953125,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.265625,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.095703125,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.705078125,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.46484375,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.267578125,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.265625,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.275390625,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.091796875,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.267578125,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.26953125,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "six",
      "scenario": "shim",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 30,
      "min": 0.4453125,
      "max": 1.291015625,
      "median": 1.263671875,
      "mean": 1.1764973958333333,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.091796875,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk1-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.267578125,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk3-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.4453125,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.265625,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.291015625,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.267578125,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.26953125,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.265625,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.095703125,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.705078125,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.46484375,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.267578125,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.265625,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.275390625,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.091796875,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.263671875,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.267578125,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.26953125,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "six",
      "scenario": "shim",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 30,
      "min": 0.0,
      "max": 0.0,
      "median": 0.0,
      "mean": 0.0,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk1-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk3-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "six",
      "scenario": "shim",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 30,
      "min": 0.0,
      "max": 1.0082390075413847,
      "median": 0.0,
      "mean": 0.16707995766950326,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.9937594026222848,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk1-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk3-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.0034553785268496,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk3",
          "role": "follower",
          "value": 1.0082390075413847,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk1",
          "role": "leader",
          "value": 1.0000945589405479,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk2",
          "role": "follower",
          "value": 1.0068503824540307,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.0,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "six",
      "scenario": "worker",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 15,
      "min": 22.40625,
      "max": 24.419921875,
      "median": 24.205078125,
      "mean": 24.113151041666665,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk4",
          "role": "worker",
          "value": 24.419921875,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk5",
          "role": "worker",
          "value": 24.212890625,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk6",
          "role": "worker",
          "value": 24.205078125,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk4",
          "role": "worker",
          "value": 24.158203125,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk5",
          "role": "worker",
          "value": 24.1796875,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk6",
          "role": "worker",
          "value": 24.357421875,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk4",
          "role": "worker",
          "value": 22.40625,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk5",
          "role": "worker",
          "value": 24.189453125,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk6",
          "role": "worker",
          "value": 24.38671875,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk4",
          "role": "worker",
          "value": 24.240234375,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk5",
          "role": "worker",
          "value": 24.091796875,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk6",
          "role": "worker",
          "value": 24.224609375,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk4",
          "role": "worker",
          "value": 24.189453125,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk5",
          "role": "worker",
          "value": 24.115234375,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk6",
          "role": "worker",
          "value": 24.3203125,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "six",
      "scenario": "worker",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 15,
      "min": 22.41015625,
      "max": 24.43359375,
      "median": 24.228515625,
      "mean": 24.126041666666666,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk4",
          "role": "worker",
          "value": 24.43359375,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk5",
          "role": "worker",
          "value": 24.236328125,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk6",
          "role": "worker",
          "value": 24.228515625,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk4",
          "role": "worker",
          "value": 24.185546875,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk5",
          "role": "worker",
          "value": 24.1953125,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk6",
          "role": "worker",
          "value": 24.392578125,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk4",
          "role": "worker",
          "value": 22.41015625,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk5",
          "role": "worker",
          "value": 24.197265625,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk6",
          "role": "worker",
          "value": 24.390625,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk4",
          "role": "worker",
          "value": 24.244140625,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk5",
          "role": "worker",
          "value": 24.095703125,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk6",
          "role": "worker",
          "value": 24.232421875,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk4",
          "role": "worker",
          "value": 24.197265625,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk5",
          "role": "worker",
          "value": 24.123046875,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk6",
          "role": "worker",
          "value": 24.328125,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "six",
      "scenario": "worker",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 15,
      "min": 0.13323777472164697,
      "max": 0.26668430242847047,
      "median": 0.1999013609389934,
      "mean": 0.17775085412096642,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.1333336846853703,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.19994907242472595,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.19994314146239658,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.13332875588159782,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.1333855325254479,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.13336101609298748,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.1999013609389934,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.26666676225781205,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.26668430242847047,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.19997886462042408,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.1333167973665964,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.19995061353146182,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.13330043124999605,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.13323777472164697,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.19992470162656914,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "six",
      "scenario": "worker",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 15,
      "min": 1.0005861804061706,
      "max": 2.015501591577615,
      "median": 1.008329845117067,
      "mean": 1.2052988333206915,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.008329845117067,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.0098422885066947,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.0041497724450512,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.006585528444473,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.0053798994390672,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.99910763433597,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.0085324467176675,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.0005861804061706,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.0024956708678072,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.0093965685492994,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk5",
          "role": "worker",
          "value": 2.015501591577615,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.0027128526581337,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk4",
          "role": "worker",
          "value": 1.009863375987808,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk5",
          "role": "worker",
          "value": 1.9934035247393018,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk6",
          "role": "worker",
          "value": 1.0035953200182461,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "six",
      "scenario": "follower",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 10,
      "min": 34.716796875,
      "max": 35.431640625,
      "median": 35.1328125,
      "mean": 35.13359375,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk2",
          "role": "follower",
          "value": 35.16796875,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk3",
          "role": "follower",
          "value": 35.22265625,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk2",
          "role": "follower",
          "value": 35.13671875,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk3",
          "role": "follower",
          "value": 34.98828125,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk2",
          "role": "follower",
          "value": 35.431640625,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk3",
          "role": "follower",
          "value": 34.716796875,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk2",
          "role": "follower",
          "value": 35.3984375,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk3",
          "role": "follower",
          "value": 35.126953125,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk2",
          "role": "follower",
          "value": 35.017578125,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk3",
          "role": "follower",
          "value": 35.12890625,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk3-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "six",
      "scenario": "follower",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 10,
      "min": 35.197265625,
      "max": 36.119140625,
      "median": 35.865234375,
      "mean": 35.8412109375,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk2",
          "role": "follower",
          "value": 35.923828125,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk3",
          "role": "follower",
          "value": 36.119140625,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk2",
          "role": "follower",
          "value": 35.78125,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk3",
          "role": "follower",
          "value": 35.806640625,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk2",
          "role": "follower",
          "value": 36.0625,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk3",
          "role": "follower",
          "value": 35.197265625,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk2",
          "role": "follower",
          "value": 36.099609375,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk3",
          "role": "follower",
          "value": 35.978515625,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk2",
          "role": "follower",
          "value": 35.662109375,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk3",
          "role": "follower",
          "value": 35.78125,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk3-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "six",
      "scenario": "follower",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 10,
      "min": 0.2665412734085261,
      "max": 0.4667534253931185,
      "median": 0.36673087783321445,
      "mean": 0.3733492685161803,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.33345148668802815,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.33331913560475224,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.2665412734085261,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.3331689983912149,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.4667534253931185,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.4666244143858933,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.3335293455501844,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.4002320450942694,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.39994015052957116,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.3999324101162445,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk3-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "six",
      "scenario": "follower",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 10,
      "min": 2.9878824753000024,
      "max": 4.020767610494217,
      "median": 3.012671853642692,
      "mean": 3.4001490256146205,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk2",
          "role": "follower",
          "value": 2.9878824753000024,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk3",
          "role": "follower",
          "value": 2.9945315870493467,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk2",
          "role": "follower",
          "value": 3.956104985701781,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk3",
          "role": "follower",
          "value": 2.990102637675087,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk2",
          "role": "follower",
          "value": 2.998194532225612,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk3",
          "role": "follower",
          "value": 4.020767610494217,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk2",
          "role": "follower",
          "value": 2.9959409972748983,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk3",
          "role": "follower",
          "value": 4.014991806761801,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk2",
          "role": "follower",
          "value": 4.015824448603685,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.0271491750597725,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk3-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "six",
      "scenario": "leader",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 38.173828125,
      "max": 38.87890625,
      "median": 38.537109375,
      "mean": 38.51875,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk1",
          "role": "leader",
          "value": 38.294921875,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk1",
          "role": "leader",
          "value": 38.87890625,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk1",
          "role": "leader",
          "value": 38.173828125,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk1",
          "role": "leader",
          "value": 38.537109375,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk1",
          "role": "leader",
          "value": 38.708984375,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk1-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "six",
      "scenario": "leader",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 40.3681640625,
      "max": 40.9033203125,
      "median": 40.580078125,
      "mean": 40.583203125,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk1",
          "role": "leader",
          "value": 40.4296875,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk1",
          "role": "leader",
          "value": 40.9033203125,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk1",
          "role": "leader",
          "value": 40.3681640625,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk1",
          "role": "leader",
          "value": 40.580078125,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk1",
          "role": "leader",
          "value": 40.634765625,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk1-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "six",
      "scenario": "leader",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 0.6664302633262128,
      "max": 0.932895456958663,
      "median": 0.733565348071361,
      "mean": 0.746688940185565,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6664302633262128,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6667893345669683,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.932895456958663,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.73376429800462,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.733565348071361,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk1-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "six",
      "scenario": "leader",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 7.0568882009502705,
      "max": 8.921415913121832,
      "median": 8.045315035806302,
      "mean": 8.016118803939726,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk1",
          "role": "leader",
          "value": 8.07499106931222,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk1",
          "role": "leader",
          "value": 8.921415913121832,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk1",
          "role": "leader",
          "value": 7.0568882009502705,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk1",
          "role": "leader",
          "value": 7.981983800508003,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk1",
          "role": "leader",
          "value": 8.045315035806302,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk1-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "six",
      "scenario": "cgroup",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "cgroup v2 memory.current",
      "status": "recorded",
      "n": 30,
      "min": 4.5078125,
      "max": 39.216796875,
      "median": 19.154296875,
      "mean": 20.323502604166666,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk1",
          "role": "leader",
          "value": 39.216796875,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk1-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk2",
          "role": "follower",
          "value": 36.890625,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk3",
          "role": "follower",
          "value": 26.251953125,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk3-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk4",
          "role": "worker",
          "value": 9.931640625,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk5",
          "role": "worker",
          "value": 6.28125,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk6",
          "role": "worker",
          "value": 7.21484375,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk1",
          "role": "leader",
          "value": 30.29296875,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk2",
          "role": "follower",
          "value": 30.802734375,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk3",
          "role": "follower",
          "value": 35.201171875,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk4",
          "role": "worker",
          "value": 5.923828125,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk5",
          "role": "worker",
          "value": 7.00390625,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk6",
          "role": "worker",
          "value": 4.5078125,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk1",
          "role": "leader",
          "value": 37.318359375,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk2",
          "role": "follower",
          "value": 31.37890625,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk3",
          "role": "follower",
          "value": 35.833984375,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk4",
          "role": "worker",
          "value": 13.01171875,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk5",
          "role": "worker",
          "value": 6.4140625,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk6",
          "role": "worker",
          "value": 4.92578125,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk1",
          "role": "leader",
          "value": 38.859375,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk2",
          "role": "follower",
          "value": 25.296875,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk3",
          "role": "follower",
          "value": 31.41015625,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk4",
          "role": "worker",
          "value": 6.6171875,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk5",
          "role": "worker",
          "value": 7.77734375,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk6",
          "role": "worker",
          "value": 6.46875,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk1",
          "role": "leader",
          "value": 36.32421875,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk2",
          "role": "follower",
          "value": 31.982421875,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk3",
          "role": "follower",
          "value": 33.59765625,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk4",
          "role": "worker",
          "value": 6.3671875,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk5",
          "role": "worker",
          "value": 11.53515625,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk6",
          "role": "worker",
          "value": 5.06640625,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "six",
      "scenario": "cgroup",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "cgroup v2 memory.current",
      "status": "recorded",
      "n": 30,
      "min": 5.2890625,
      "max": 42.6015625,
      "median": 20.365234375,
      "mean": 21.811979166666667,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk1",
          "role": "leader",
          "value": 42.6015625,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk1-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk2",
          "role": "follower",
          "value": 38.64453125,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk3",
          "role": "follower",
          "value": 28.15234375,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk3-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk4",
          "role": "worker",
          "value": 10.68359375,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk5",
          "role": "worker",
          "value": 7.04296875,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk6",
          "role": "worker",
          "value": 7.9765625,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk1",
          "role": "leader",
          "value": 33.4375,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk2",
          "role": "follower",
          "value": 32.44140625,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk3",
          "role": "follower",
          "value": 37.02734375,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk4",
          "role": "worker",
          "value": 6.6796875,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk5",
          "role": "worker",
          "value": 7.796875,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk6",
          "role": "worker",
          "value": 5.2890625,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk1",
          "role": "leader",
          "value": 40.6484375,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk2",
          "role": "follower",
          "value": 33.125,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk3",
          "role": "follower",
          "value": 37.66796875,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk4",
          "role": "worker",
          "value": 13.74609375,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk5",
          "role": "worker",
          "value": 7.171875,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk6",
          "role": "worker",
          "value": 5.66796875,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk1",
          "role": "leader",
          "value": 41.99609375,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk2",
          "role": "follower",
          "value": 26.984375,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk3",
          "role": "follower",
          "value": 33.2421875,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk4",
          "role": "worker",
          "value": 7.37109375,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk5",
          "role": "worker",
          "value": 8.5078125,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk6",
          "role": "worker",
          "value": 7.2109375,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk1",
          "role": "leader",
          "value": 39.04296875,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk2",
          "role": "follower",
          "value": 33.61328125,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk3",
          "role": "follower",
          "value": 35.359375,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk4",
          "role": "worker",
          "value": 7.11328125,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk5",
          "role": "worker",
          "value": 12.30078125,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk6",
          "role": "worker",
          "value": 5.81640625,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "six",
      "scenario": "cgroup",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "cgroup v2 usage_usec",
      "status": "recorded",
      "n": 30,
      "min": 0.09195684293153802,
      "max": 0.9551316865291706,
      "median": 0.24662546017811898,
      "mean": 0.3356623345879629,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.6944336629911803,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk1-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.3701044741047762,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk2-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.36119128172402165,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk3-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.15240040159537827,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk4-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.14996180431854447,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk5-idle.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.1678855911145923,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk6-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.5961363366762523,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk1-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.30286418544227306,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk2-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.3176299963062486,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk3-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.09195684293153802,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk4-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.12126078761888469,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk5-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.1187379806783914,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk6-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.9551316865291706,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk1-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.5136688125512039,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk2-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.5157399670315399,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk3-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.1797046601054571,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk4-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.1903867349139649,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk5-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.17713838078055077,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk6-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.7777701441313152,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk1-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.416171246790609,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk2-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.4383274652531589,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk3-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.14893092644498382,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk4-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.13297017369344324,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk5-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.14388446149723993,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk6-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk1",
          "role": "leader",
          "value": 0.7189473913170662,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk1-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk2",
          "role": "follower",
          "value": 0.43244861909844984,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk2-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk3",
          "role": "follower",
          "value": 0.4183692942226033,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk3-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.1420982597124958,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk4-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.15556176387625892,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk5-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.16805670418729401,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk6-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "six",
      "scenario": "cgroup",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "cgroup v2 usage_usec",
      "status": "recorded",
      "n": 30,
      "min": 0.4514483143591621,
      "max": 8.221143990130724,
      "median": 2.1303367815795227,
      "mean": 2.8327135938901327,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk1",
          "role": "leader",
          "value": 8.205099362916513,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk1-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk2",
          "role": "follower",
          "value": 3.6479057140937727,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk2-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.6624119486809197,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk3-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.4974091125962492,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk4-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.4797383679961344,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk5-peak.jsonl"
        },
        {
          "round": 1,
          "attempt": "20261204T203156.355784Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.5711603905667452,
          "raw": "raw/trials/six/spec14/round-01/20261204T203156.355784Z/lk6-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk1",
          "role": "leader",
          "value": 7.588457248857951,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk1-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk2",
          "role": "follower",
          "value": 3.4534818472683697,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk2-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.527125071401533,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk3-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.5474818689209487,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk4-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.633791488606388,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk5-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204356.591169Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.5950808791810649,
          "raw": "raw/trials/six/spec14/round-02/20261204T204356.591169Z/lk6-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk1",
          "role": "leader",
          "value": 7.970150346841821,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk1-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk2",
          "role": "follower",
          "value": 3.656697991320097,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk2-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.638593649116742,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk3-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.5844445528728884,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk4-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.6615445615260167,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk5-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205553.215274Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.5856542938141278,
          "raw": "raw/trials/six/spec14/round-03/20261204T205553.215274Z/lk6-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk1",
          "role": "leader",
          "value": 8.221143990130724,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk1-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk2",
          "role": "follower",
          "value": 3.8225211184230425,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk2-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.731533385204418,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk3-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.6835096883469445,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk4-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.5298767132282937,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk5-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210748.495444Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.4558139822722079,
          "raw": "raw/trials/six/spec14/round-04/20261204T210748.495444Z/lk6-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk1",
          "role": "leader",
          "value": 7.874653790609262,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk1-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk2",
          "role": "follower",
          "value": 3.6048048162890978,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk2-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk3",
          "role": "follower",
          "value": 3.5012007358741326,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk3-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk4",
          "role": "worker",
          "value": 0.4514483143591621,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk4-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk5",
          "role": "worker",
          "value": 0.7914808694977398,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk5-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211944.780935Z",
          "node": "lk6",
          "role": "worker",
          "value": 0.8071917158906754,
          "raw": "raw/trials/six/spec14/round-05/20261204T211944.780935Z/lk6-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "single",
      "scenario": "single-shim",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 0.52734375,
      "max": 1.265625,
      "median": 1.265625,
      "mean": 1.083203125,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203028.685715Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.265625,
          "raw": "raw/trials/single/spec14/round-01/20261204T203028.685715Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204227.309562Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.265625,
          "raw": "raw/trials/single/spec14/round-02/20261204T204227.309562Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205425.315064Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.52734375,
          "raw": "raw/trials/single/spec14/round-03/20261204T205425.315064Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210621.278902Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.265625,
          "raw": "raw/trials/single/spec14/round-04/20261204T210621.278902Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211816.770202Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.091796875,
          "raw": "raw/trials/single/spec14/round-05/20261204T211816.770202Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "single",
      "scenario": "single-shim",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 0.52734375,
      "max": 1.265625,
      "median": 1.265625,
      "mean": 1.083203125,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203028.685715Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.265625,
          "raw": "raw/trials/single/spec14/round-01/20261204T203028.685715Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204227.309562Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.265625,
          "raw": "raw/trials/single/spec14/round-02/20261204T204227.309562Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205425.315064Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.52734375,
          "raw": "raw/trials/single/spec14/round-03/20261204T205425.315064Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210621.278902Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.265625,
          "raw": "raw/trials/single/spec14/round-04/20261204T210621.278902Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211816.770202Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.091796875,
          "raw": "raw/trials/single/spec14/round-05/20261204T211816.770202Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "single",
      "scenario": "single-shim",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 0.0,
      "max": 0.0,
      "median": 0.0,
      "mean": 0.0,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203028.685715Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec14/round-01/20261204T203028.685715Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204227.309562Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec14/round-02/20261204T204227.309562Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205425.315064Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec14/round-03/20261204T205425.315064Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210621.278902Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec14/round-04/20261204T210621.278902Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211816.770202Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec14/round-05/20261204T211816.770202Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "single",
      "scenario": "single-shim",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 0.0,
      "max": 1.009249972804498,
      "median": 0.0,
      "mean": 0.40180248604887453,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203028.685715Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec14/round-01/20261204T203028.685715Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204227.309562Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.009249972804498,
          "raw": "raw/trials/single/spec14/round-02/20261204T204227.309562Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205425.315064Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec14/round-03/20261204T205425.315064Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210621.278902Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.9997624574398748,
          "raw": "raw/trials/single/spec14/round-04/20261204T210621.278902Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211816.770202Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0,
          "raw": "raw/trials/single/spec14/round-05/20261204T211816.770202Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "single",
      "scenario": "single",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 29.90234375,
      "max": 31.04296875,
      "median": 30.8828125,
      "mean": 30.680078125,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203028.685715Z",
          "node": "kubecrun",
          "role": "single",
          "value": 31.04296875,
          "raw": "raw/trials/single/spec14/round-01/20261204T203028.685715Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204227.309562Z",
          "node": "kubecrun",
          "role": "single",
          "value": 30.8828125,
          "raw": "raw/trials/single/spec14/round-02/20261204T204227.309562Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205425.315064Z",
          "node": "kubecrun",
          "role": "single",
          "value": 29.90234375,
          "raw": "raw/trials/single/spec14/round-03/20261204T205425.315064Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210621.278902Z",
          "node": "kubecrun",
          "role": "single",
          "value": 31.03125,
          "raw": "raw/trials/single/spec14/round-04/20261204T210621.278902Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211816.770202Z",
          "node": "kubecrun",
          "role": "single",
          "value": 30.541015625,
          "raw": "raw/trials/single/spec14/round-05/20261204T211816.770202Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "single",
      "scenario": "single",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "process PSS",
      "status": "recorded",
      "n": 5,
      "min": 30.01171875,
      "max": 31.4228515625,
      "median": 31.3134765625,
      "mean": 30.9896484375,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203028.685715Z",
          "node": "kubecrun",
          "role": "single",
          "value": 31.4228515625,
          "raw": "raw/trials/single/spec14/round-01/20261204T203028.685715Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204227.309562Z",
          "node": "kubecrun",
          "role": "single",
          "value": 31.3134765625,
          "raw": "raw/trials/single/spec14/round-02/20261204T204227.309562Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205425.315064Z",
          "node": "kubecrun",
          "role": "single",
          "value": 30.01171875,
          "raw": "raw/trials/single/spec14/round-03/20261204T205425.315064Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210621.278902Z",
          "node": "kubecrun",
          "role": "single",
          "value": 31.3837890625,
          "raw": "raw/trials/single/spec14/round-04/20261204T210621.278902Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211816.770202Z",
          "node": "kubecrun",
          "role": "single",
          "value": 30.81640625,
          "raw": "raw/trials/single/spec14/round-05/20261204T211816.770202Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "single",
      "scenario": "single",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 0.06665554198113369,
      "max": 0.13337974981527242,
      "median": 0.06670945293569325,
      "mean": 0.09335556083538055,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203028.685715Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.06665554198113369,
          "raw": "raw/trials/single/spec14/round-01/20261204T203028.685715Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204227.309562Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.13337103741452444,
          "raw": "raw/trials/single/spec14/round-02/20261204T204227.309562Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205425.315064Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.06666202203027892,
          "raw": "raw/trials/single/spec14/round-03/20261204T205425.315064Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210621.278902Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.06670945293569325,
          "raw": "raw/trials/single/spec14/round-04/20261204T210621.278902Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211816.770202Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.13337974981527242,
          "raw": "raw/trials/single/spec14/round-05/20261204T211816.770202Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "single",
      "scenario": "single",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "process CPU ticks",
      "status": "recorded",
      "n": 5,
      "min": 1.0040952184138243,
      "max": 2.0007604290162564,
      "median": 1.0103438212349858,
      "mean": 1.4018722479611407,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203028.685715Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.9882779917793414,
          "raw": "raw/trials/single/spec14/round-01/20261204T203028.685715Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204227.309562Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.0103438212349858,
          "raw": "raw/trials/single/spec14/round-02/20261204T204227.309562Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205425.315064Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.0040952184138243,
          "raw": "raw/trials/single/spec14/round-03/20261204T205425.315064Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210621.278902Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.005883779361296,
          "raw": "raw/trials/single/spec14/round-04/20261204T210621.278902Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211816.770202Z",
          "node": "kubecrun",
          "role": "single",
          "value": 2.0007604290162564,
          "raw": "raw/trials/single/spec14/round-05/20261204T211816.770202Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "single",
      "scenario": "single-cgroup",
      "metric": "memory",
      "phase": "idle",
      "unit": "MiB",
      "accounting": "cgroup v2 memory.current",
      "status": "recorded",
      "n": 5,
      "min": 4.53125,
      "max": 18.421875,
      "median": 7.611328125,
      "mean": 10.341015625,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203028.685715Z",
          "node": "kubecrun",
          "role": "single",
          "value": 4.53125,
          "raw": "raw/trials/single/spec14/round-01/20261204T203028.685715Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204227.309562Z",
          "node": "kubecrun",
          "role": "single",
          "value": 7.611328125,
          "raw": "raw/trials/single/spec14/round-02/20261204T204227.309562Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205425.315064Z",
          "node": "kubecrun",
          "role": "single",
          "value": 15.7890625,
          "raw": "raw/trials/single/spec14/round-03/20261204T205425.315064Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210621.278902Z",
          "node": "kubecrun",
          "role": "single",
          "value": 5.3515625,
          "raw": "raw/trials/single/spec14/round-04/20261204T210621.278902Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211816.770202Z",
          "node": "kubecrun",
          "role": "single",
          "value": 18.421875,
          "raw": "raw/trials/single/spec14/round-05/20261204T211816.770202Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "single",
      "scenario": "single-cgroup",
      "metric": "memory",
      "phase": "peak",
      "unit": "MiB",
      "accounting": "cgroup v2 memory.current",
      "status": "recorded",
      "n": 5,
      "min": 5.5546875,
      "max": 19.9140625,
      "median": 8.71484375,
      "mean": 11.51875,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203028.685715Z",
          "node": "kubecrun",
          "role": "single",
          "value": 5.5546875,
          "raw": "raw/trials/single/spec14/round-01/20261204T203028.685715Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204227.309562Z",
          "node": "kubecrun",
          "role": "single",
          "value": 8.71484375,
          "raw": "raw/trials/single/spec14/round-02/20261204T204227.309562Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205425.315064Z",
          "node": "kubecrun",
          "role": "single",
          "value": 17.04296875,
          "raw": "raw/trials/single/spec14/round-03/20261204T205425.315064Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210621.278902Z",
          "node": "kubecrun",
          "role": "single",
          "value": 6.3671875,
          "raw": "raw/trials/single/spec14/round-04/20261204T210621.278902Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211816.770202Z",
          "node": "kubecrun",
          "role": "single",
          "value": 19.9140625,
          "raw": "raw/trials/single/spec14/round-05/20261204T211816.770202Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "single",
      "scenario": "single-cgroup",
      "metric": "cpu",
      "phase": "idle",
      "unit": "% of one core",
      "accounting": "cgroup v2 usage_usec",
      "status": "recorded",
      "n": 5,
      "min": 0.0988746185872577,
      "max": 0.18198333064795771,
      "median": 0.10193871503103286,
      "mean": 0.12107962438892121,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203028.685715Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0997633496831628,
          "raw": "raw/trials/single/spec14/round-01/20261204T203028.685715Z/kubecrun-idle.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204227.309562Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.0988746185872577,
          "raw": "raw/trials/single/spec14/round-02/20261204T204227.309562Z/kubecrun-idle.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205425.315064Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.12283810799519497,
          "raw": "raw/trials/single/spec14/round-03/20261204T205425.315064Z/kubecrun-idle.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210621.278902Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.10193871503103286,
          "raw": "raw/trials/single/spec14/round-04/20261204T210621.278902Z/kubecrun-idle.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211816.770202Z",
          "node": "kubecrun",
          "role": "single",
          "value": 0.18198333064795771,
          "raw": "raw/trials/single/spec14/round-05/20261204T211816.770202Z/kubecrun-idle.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "single",
      "scenario": "single-cgroup",
      "metric": "cpu",
      "phase": "peak",
      "unit": "% of one core",
      "accounting": "cgroup v2 usage_usec",
      "status": "recorded",
      "n": 5,
      "min": 1.7567691480772671,
      "max": 2.5682761247067174,
      "median": 1.8701574527675124,
      "mean": 2.000725957972147,
      "observations": [
        {
          "round": 1,
          "attempt": "20261204T203028.685715Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.7567691480772671,
          "raw": "raw/trials/single/spec14/round-01/20261204T203028.685715Z/kubecrun-peak.jsonl"
        },
        {
          "round": 2,
          "attempt": "20261204T204227.309562Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.8701574527675124,
          "raw": "raw/trials/single/spec14/round-02/20261204T204227.309562Z/kubecrun-peak.jsonl"
        },
        {
          "round": 3,
          "attempt": "20261204T205425.315064Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.953668066467778,
          "raw": "raw/trials/single/spec14/round-03/20261204T205425.315064Z/kubecrun-peak.jsonl"
        },
        {
          "round": 4,
          "attempt": "20261204T210621.278902Z",
          "node": "kubecrun",
          "role": "single",
          "value": 1.8547589978414594,
          "raw": "raw/trials/single/spec14/round-04/20261204T210621.278902Z/kubecrun-peak.jsonl"
        },
        {
          "round": 5,
          "attempt": "20261204T211816.770202Z",
          "node": "kubecrun",
          "role": "single",
          "value": 2.5682761247067174,
          "raw": "raw/trials/single/spec14/round-05/20261204T211816.770202Z/kubecrun-peak.jsonl"
        }
      ]
    },
    {
      "build": "Spec 14",
      "fixture": "binary",
      "scenario": "size",
      "metric": "size",
      "phase": "stripped",
      "unit": "MiB",
      "accounting": "file size",
      "status": "recorded",
      "n": 1,
      "min": 49.21186065673828,
      "max": 49.21186065673828,
      "median": 49.21186065673828,
      "mean": 49.21186065673828,
      "bytes": 51602376,
      "observations": []
    },
    {
      "build": "Spec 14",
      "fixture": "binary",
      "scenario": "size",
      "metric": "size",
      "phase": "unstripped",
      "unit": "MiB",
      "accounting": "file size",
      "status": "recorded",
      "n": 1,
      "min": 794.2439575195312,
      "max": 794.2439575195312,
      "median": 794.2439575195312,
      "mean": 794.2439575195312,
      "bytes": 832825152,
      "observations": []
    }
  ]
};
