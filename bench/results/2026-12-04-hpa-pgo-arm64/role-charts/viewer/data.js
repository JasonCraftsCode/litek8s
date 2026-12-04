// Edit these observations, then refresh index.html. Units are MiB, percent of one core, or bytes.
window.litek8sBenchmarks = {
  "labels": {
    "shim": "crun-shim",
    "worker": "Worker node",
    "follower": "Control plane follower",
    "leader": "Control plane leader",
    "cgroup": "Service cgroup",
    "single": "Single node",
    "single-cgroup": "Single-node service cgroup",
    "size": "litek8s executable"
  },
  "rows": [
    {
      "fixture": "colocated",
      "scenario": "shim",
      "build": "Upstream fork point",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          1.33203125,
          1.33984375,
          1.33984375,
          1.3359375,
          1.33984375
        ],
        [
          1.33203125,
          1.33984375,
          1.33984375,
          1.3359375,
          1.33984375
        ]
      ]
    },
    {
      "fixture": "colocated",
      "scenario": "shim",
      "build": "Upstream fork point",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.0,
          0.0,
          0.0,
          0.0,
          0.0
        ],
        [
          1.0026401751699816,
          1.0001158234135095,
          1.0032552140367348,
          1.0004764348821025,
          0.9991778814350447
        ]
      ]
    },
    {
      "fixture": "roles",
      "scenario": "shim",
      "build": "Upstream fork point",
      "metric": "memory",
      "phases": [
        "1 running shim",
        "8 running shims"
      ],
      "samples": [
        [
          1.3359375,
          1.3359375,
          1.3359375
        ],
        [
          2.90234375,
          2.8984375,
          2.90625
        ]
      ]
    },
    {
      "fixture": "roles",
      "scenario": "shim",
      "build": "Spec 12 PGO",
      "metric": "memory",
      "phases": [
        "1 running shim",
        "8 running shims"
      ],
      "samples": [
        [
          0.890625,
          0.890625,
          0.890625
        ],
        [
          2.26171875,
          2.2578125,
          2.26171875
        ]
      ]
    },
    {
      "fixture": "roles",
      "scenario": "shim",
      "build": "Spec 13 PGO",
      "metric": "memory",
      "phases": [
        "1 running shim",
        "8 running shims"
      ],
      "samples": [
        [
          0.921875,
          0.92578125,
          0.921875
        ],
        [
          2.30859375,
          2.3125,
          2.3125
        ]
      ]
    },
    {
      "fixture": "roles",
      "scenario": "shim",
      "build": "HPA-default PGO",
      "metric": "memory",
      "phases": [
        "1 running shim",
        "8 running shims"
      ],
      "samples": [
        [
          1.046875,
          1.046875,
          1.046875
        ],
        [
          2.546875,
          2.54296875,
          2.54296875
        ]
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "worker",
      "build": "Public v0.2.26",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          17.3984375,
          17.52734375,
          17.51953125,
          17.5234375,
          17.53515625,
          17.52734375
        ],
        [
          20.015625,
          20.1015625,
          20.13671875,
          20.046875,
          20.0234375,
          19.9765625
        ]
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "worker",
      "build": "Public v0.2.26",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.11085466402631859,
          0.12255537284669071,
          0.1118503580996335,
          0.1319212615712187,
          0.11640676692755429,
          0.11624546033147197
        ],
        [
          2.5762199440650346,
          2.206010168023495,
          2.592378142895213,
          2.218730086005195,
          1.9508323561368952,
          1.9203462854401
        ]
      ]
    },
    {
      "fixture": "colocated",
      "scenario": "worker",
      "build": "Upstream fork point",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          19.046875,
          18.9296875
        ],
        [
          19.3681640625,
          19.1845703125
        ]
      ]
    },
    {
      "fixture": "colocated",
      "scenario": "worker",
      "build": "Upstream fork point",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.13329417648059924,
          0.13332727410648035
        ],
        [
          1.9961296284105492,
          1.9965122627804648
        ]
      ]
    },
    {
      "fixture": "roles",
      "scenario": "worker",
      "build": "Upstream fork point",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          17.76171875,
          17.8984375,
          17.75
        ],
        [
          19.0478515625,
          19.1064453125,
          19.0439453125
        ]
      ]
    },
    {
      "fixture": "roles",
      "scenario": "worker",
      "build": "Upstream fork point",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.015632895970760567,
          0.01126944942427338,
          0.01535883068819106
        ],
        []
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "worker",
      "build": "Pre-Spec 12 PGO · GNU",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          14.8310546875,
          14.8310546875,
          14.8271484375,
          14.7099609375,
          14.681640625,
          14.8271484375
        ],
        [
          16.0234375,
          16.01171875,
          16.203125,
          15.90234375,
          14.8681640625,
          16.07421875
        ]
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "worker",
      "build": "Pre-Spec 12 PGO · GNU",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.09729799972225414,
          0.10325200393907234,
          0.20171596319458704,
          0.2117853411046382,
          0.11868106169572985,
          0.12493976412928481
        ],
        [
          3.1082374122238576,
          1.5246455308584117,
          1.9423737001738783,
          2.5271789775278233,
          1.8812261745872856,
          2.478714768402231
        ]
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "worker",
      "build": "Spec 12 PGO · GNU",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          17.1240234375,
          17.1201171875,
          17.1279296875,
          17.123046875,
          17.1318359375,
          17.2490234375
        ],
        [
          19.35546875,
          18.875,
          19.26953125,
          18.3701171875,
          19.26171875,
          19.1484375
        ]
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "worker",
      "build": "Spec 12 PGO · GNU",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.12733378238083912,
          0.135824524684611,
          0.09887921459021318,
          0.11565834543821747,
          0.10231771465736035,
          0.10864814035213229
        ],
        [
          3.1077815455532307,
          1.2575827943068345,
          2.8603292593722283,
          1.5401876143827966,
          1.61442237359045,
          2.125655455722191
        ]
      ]
    },
    {
      "fixture": "roles",
      "scenario": "worker",
      "build": "Spec 12 PGO",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          14.37109375,
          14.234375,
          14.2265625
        ],
        [
          14.9189453125,
          14.8134765625,
          14.8564453125
        ]
      ]
    },
    {
      "fixture": "roles",
      "scenario": "worker",
      "build": "Spec 12 PGO",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.012363155121803745,
          0.011723396455706178,
          0.015184664100005116
        ],
        []
      ]
    },
    {
      "fixture": "roles",
      "scenario": "worker",
      "build": "Spec 13 PGO",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          15.25,
          15.04296875,
          15.16796875
        ],
        [
          15.658203125,
          15.69921875,
          15.681640625
        ]
      ]
    },
    {
      "fixture": "roles",
      "scenario": "worker",
      "build": "Spec 13 PGO",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.014241690988220456,
          0.014909008886845584,
          0.012915606419809494
        ],
        []
      ]
    },
    {
      "fixture": "roles",
      "scenario": "worker",
      "build": "HPA-default PGO",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          15.08203125,
          15.21484375,
          15.20703125
        ],
        [
          15.857421875,
          15.845703125,
          15.904296875
        ]
      ]
    },
    {
      "fixture": "roles",
      "scenario": "worker",
      "build": "HPA-default PGO",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.01249908127586262,
          0.01509724585372416,
          0.010885998065357356
        ],
        []
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "follower",
      "build": "Public v0.2.26",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          22.8828125,
          22.953125,
          22.94921875,
          22.97265625,
          22.94140625,
          22.9765625
        ],
        [
          23.75390625,
          23.81640625,
          23.8125,
          23.82421875,
          23.71484375,
          23.86328125
        ]
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "follower",
      "build": "Public v0.2.26",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.2882236163959975,
          0.29450184663361123,
          0.32460034180176023,
          0.3219556076237858,
          0.30281439360032586,
          0.3079039787856413
        ],
        [
          5.399235587013286,
          5.253952272078101,
          5.109898533677065,
          4.939042086318434,
          4.423061712911306,
          4.384698300115775
        ]
      ]
    },
    {
      "fixture": "colocated",
      "scenario": "follower",
      "build": "Upstream fork point",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          25.427734375,
          25.513671875
        ],
        [
          26.8251953125,
          26.8759765625
        ]
      ]
    },
    {
      "fixture": "colocated",
      "scenario": "follower",
      "build": "Upstream fork point",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.2666437804887773,
          0.26660441501564847
        ],
        [
          9.968516832030073,
          9.977382670319958
        ]
      ]
    },
    {
      "fixture": "roles",
      "scenario": "follower",
      "build": "Upstream fork point",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          25.28125,
          25.26953125,
          25.28125
        ],
        [
          26.3173828125,
          26.3408203125,
          26.44921875
        ]
      ]
    },
    {
      "fixture": "roles",
      "scenario": "follower",
      "build": "Upstream fork point",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.17694319447497284,
          0.2298803307168911,
          0.1667544080931228
        ],
        []
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "follower",
      "build": "Pre-Spec 12 PGO · GNU",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          22.943359375,
          22.9951171875,
          22.912109375,
          23.130859375,
          23.064453125,
          22.9677734375
        ],
        [
          23.787109375,
          23.7763671875,
          23.794921875,
          23.94921875,
          23.755859375,
          23.6396484375
        ]
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "follower",
      "build": "Pre-Spec 12 PGO · GNU",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.27244226765844726,
          0.2787779498507776,
          0.3005698035053923,
          0.30917459984368156,
          0.28956651668534805,
          0.30126716464963815
        ],
        [
          5.423990525970719,
          5.435379913905104,
          4.456347888302298,
          4.750165875416973,
          5.114705271580297,
          5.192606087910255
        ]
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "follower",
      "build": "Spec 12 PGO · GNU",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          26.068359375,
          26.146484375,
          26.212890625,
          26.2216796875,
          26.416015625,
          26.2255859375
        ],
        [
          27.166015625,
          27.693359375,
          27.408203125,
          27.3896484375,
          27.072265625,
          27.0712890625
        ]
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "follower",
      "build": "Spec 12 PGO · GNU",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.3149797203026239,
          0.3146268844976993,
          0.2705692349557283,
          0.2757543198303137,
          0.28644277694595416,
          0.2986860073363603
        ],
        [
          4.770149552164999,
          4.783604692775328,
          5.253152328227725,
          5.256708736503163,
          4.304369658979196,
          4.771615582279513
        ]
      ]
    },
    {
      "fixture": "roles",
      "scenario": "follower",
      "build": "Spec 12 PGO",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          20.64453125,
          21.03125,
          20.51171875
        ],
        [
          23.5205078125,
          23.7939453125,
          23.4111328125
        ]
      ]
    },
    {
      "fixture": "roles",
      "scenario": "follower",
      "build": "Spec 12 PGO",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.20916755441843135,
          0.19583828657052468,
          0.21784913754253854
        ],
        []
      ]
    },
    {
      "fixture": "roles",
      "scenario": "follower",
      "build": "Spec 13 PGO",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          21.73828125,
          21.28125,
          21.0703125
        ],
        [
          24.748046875,
          24.544921875,
          24.701171875
        ]
      ]
    },
    {
      "fixture": "roles",
      "scenario": "follower",
      "build": "Spec 13 PGO",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.23997721519968052,
          0.20511632549848643,
          0.21145497832357585
        ],
        []
      ]
    },
    {
      "fixture": "roles",
      "scenario": "follower",
      "build": "HPA-default PGO",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          22.5078125,
          22.5546875,
          22.421875
        ],
        [
          25.017578125,
          25.435546875,
          25.505859375
        ]
      ]
    },
    {
      "fixture": "roles",
      "scenario": "follower",
      "build": "HPA-default PGO",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.2065940039279298,
          0.20911398094681802,
          0.17057483219618055
        ],
        []
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "leader",
      "build": "Public v0.2.26",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          24.35546875,
          24.25390625,
          24.26171875
        ],
        [
          31.7734375,
          31.640625,
          31.67578125
        ]
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "leader",
      "build": "Public v0.2.26",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.6123402501447602,
          0.6906262543996649,
          0.6819568260449872
        ],
        [
          12.648144531314323,
          13.06736918767913,
          10.77083929753371
        ]
      ]
    },
    {
      "fixture": "colocated",
      "scenario": "leader",
      "build": "Upstream fork point",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          32.53515625
        ],
        [
          35.08203125
        ]
      ]
    },
    {
      "fixture": "colocated",
      "scenario": "leader",
      "build": "Upstream fork point",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.5332918777470055
        ],
        [
          27.98975202812069
        ]
      ]
    },
    {
      "fixture": "roles",
      "scenario": "leader",
      "build": "Upstream fork point",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          30.91015625,
          30.86328125,
          30.8203125
        ],
        [
          32.2861328125,
          31.9658203125,
          32.2509765625
        ]
      ]
    },
    {
      "fixture": "roles",
      "scenario": "leader",
      "build": "Upstream fork point",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.23548742876409798,
          0.28594765776454645,
          0.22807845856851558
        ],
        []
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "leader",
      "build": "Pre-Spec 12 PGO · GNU",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          25.0302734375,
          24.9677734375,
          24.943359375
        ],
        [
          32.03515625,
          32.3203125,
          31.9716796875
        ]
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "leader",
      "build": "Pre-Spec 12 PGO · GNU",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.5201146605276566,
          0.5966066018551484,
          0.5768953602718181
        ],
        [
          13.193204753703355,
          10.340517903233712,
          12.726852688635482
        ]
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "leader",
      "build": "Spec 12 PGO · GNU",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          29.947265625,
          29.4912109375,
          29.7802734375
        ],
        [
          38.2138671875,
          37.390625,
          37.5546875
        ]
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "leader",
      "build": "Spec 12 PGO · GNU",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.6247052244503597,
          0.5355258384435158,
          0.5534852410055701
        ],
        [
          11.675023104482255,
          11.961609209649852,
          10.101070304392074
        ]
      ]
    },
    {
      "fixture": "roles",
      "scenario": "leader",
      "build": "Spec 12 PGO",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          28.60546875,
          28.78515625,
          28.7421875
        ],
        [
          32.0283203125,
          31.7158203125,
          31.8681640625
        ]
      ]
    },
    {
      "fixture": "roles",
      "scenario": "leader",
      "build": "Spec 12 PGO",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.5248496206935821,
          0.2694995596169099,
          0.20339466140420318
        ],
        []
      ]
    },
    {
      "fixture": "roles",
      "scenario": "leader",
      "build": "Spec 13 PGO",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          29.9140625,
          30.01171875,
          29.9765625
        ],
        [
          33.216796875,
          33.041015625,
          33.435546875
        ]
      ]
    },
    {
      "fixture": "roles",
      "scenario": "leader",
      "build": "Spec 13 PGO",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.324812733852527,
          0.3442511654797279,
          0.2752775520363095
        ],
        []
      ]
    },
    {
      "fixture": "roles",
      "scenario": "leader",
      "build": "HPA-default PGO",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          31.2890625,
          31.09375,
          31.1796875
        ],
        [
          34.451171875,
          33.904296875,
          34.248046875
        ]
      ]
    },
    {
      "fixture": "roles",
      "scenario": "leader",
      "build": "HPA-default PGO",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.21645242511751156,
          0.21113824336836412,
          0.23208820361703403
        ],
        []
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "cgroup",
      "build": "Public v0.2.26",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          19.48828125,
          18.37109375,
          18.3046875,
          1.01171875,
          0.94140625,
          19.39453125,
          18.49609375,
          18.5234375,
          1.1953125,
          1.01171875,
          19.20703125,
          18.2578125,
          18.4921875,
          1.18359375,
          0.9453125
        ],
        [
          25.37890625,
          19.296875,
          19.33203125,
          3.5234375,
          2.16796875,
          25.2734375,
          19.25,
          19.26171875,
          2.87109375,
          3.03125,
          25.2890625,
          19.21875,
          19.21875,
          3.1875,
          2.109375
        ]
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "cgroup",
      "build": "Public v0.2.26",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.6123402501447602,
          0.2882236163959975,
          0.29450184663361123,
          0.11085466402631859,
          0.12255537284669071,
          0.6906262543996649,
          0.32460034180176023,
          0.3219556076237858,
          0.1118503580996335,
          0.1319212615712187,
          0.6819568260449872,
          0.30281439360032586,
          0.3079039787856413,
          0.11640676692755429,
          0.11624546033147197
        ],
        [
          12.648144531314323,
          5.399235587013286,
          5.253952272078101,
          2.5762199440650346,
          2.206010168023495,
          13.06736918767913,
          5.109898533677065,
          4.939042086318434,
          2.592378142895213,
          2.218730086005195,
          10.77083929753371,
          4.423061712911306,
          4.384698300115775,
          1.9508323561368952,
          1.9203462854401
        ]
      ]
    },
    {
      "fixture": "colocated",
      "scenario": "cgroup",
      "build": "Upstream fork point",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          26.625,
          20.34765625,
          20.513671875,
          1.693359375,
          1.693359375
        ],
        [
          30.9375,
          22.94140625,
          23.1015625,
          3.47265625,
          3.046875
        ]
      ]
    },
    {
      "fixture": "colocated",
      "scenario": "cgroup",
      "build": "Upstream fork point",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.508440476243995,
          0.28304903908334933,
          0.30264933192576415,
          0.13049499877450665,
          0.11618138665638697
        ],
        [
          30.444853134587273,
          11.761853010112283,
          11.805638270829387,
          3.602115720948256,
          3.5392878894586337
        ]
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "cgroup",
      "build": "Pre-Spec 12 PGO · GNU",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          22.00390625,
          20.20703125,
          20.29296875,
          2.6171875,
          2.85546875,
          21.8125,
          20.37109375,
          20.20703125,
          2.72265625,
          2.6328125,
          21.8359375,
          20.32421875,
          20.33984375,
          2.58984375,
          2.60546875
        ],
        [
          28.19921875,
          21.04296875,
          21.06640625,
          10.94921875,
          6.859375,
          28.5390625,
          21.13671875,
          21.109375,
          8.8984375,
          8.74609375,
          28.1171875,
          21.015625,
          21.03125,
          8.8671875,
          8.87109375
        ]
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "cgroup",
      "build": "Pre-Spec 12 PGO · GNU",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.5201146605276566,
          0.27244226765844726,
          0.2787779498507776,
          0.09729799972225414,
          0.10325200393907234,
          0.5966066018551484,
          0.3005698035053923,
          0.30917459984368156,
          0.20171596319458704,
          0.2117853411046382,
          0.5768953602718181,
          0.28956651668534805,
          0.30126716464963815,
          0.11868106169572985,
          0.12493976412928481
        ],
        [
          13.193204753703355,
          5.423990525970719,
          5.435379913905104,
          3.1082374122238576,
          1.5246455308584117,
          10.340517903233712,
          4.456347888302298,
          4.750165875416973,
          1.9423737001738783,
          2.5271789775278233,
          12.726852688635482,
          5.114705271580297,
          5.192606087910255,
          1.8812261745872856,
          2.478714768402231
        ]
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "cgroup",
      "build": "Spec 12 PGO · GNU",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          23.921875,
          21.0625,
          21.08203125,
          2.8046875,
          2.89453125,
          23.5,
          21.08203125,
          20.828125,
          3.0390625,
          3.01171875,
          23.828125,
          21.0,
          21.1640625,
          3.04296875,
          2.96484375
        ],
        [
          30.90234375,
          22.15234375,
          22.171875,
          11.83984375,
          7.42578125,
          30.74609375,
          21.91015625,
          21.859375,
          11.5390625,
          7.31640625,
          30.7890625,
          21.9140625,
          21.8828125,
          9.31640625,
          9.5390625
        ]
      ]
    },
    {
      "fixture": "dedicated",
      "scenario": "cgroup",
      "build": "Spec 12 PGO · GNU",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.6247052244503597,
          0.3149797203026239,
          0.3146268844976993,
          0.12733378238083912,
          0.135824524684611,
          0.5355258384435158,
          0.2705692349557283,
          0.2757543198303137,
          0.09887921459021318,
          0.11565834543821747,
          0.5534852410055701,
          0.28644277694595416,
          0.2986860073363603,
          0.10231771465736035,
          0.10864814035213229
        ],
        [
          11.675023104482255,
          4.770149552164999,
          4.783604692775328,
          3.1077815455532307,
          1.2575827943068345,
          11.961609209649852,
          5.253152328227725,
          5.256708736503163,
          2.8603292593722283,
          1.5401876143827966,
          10.101070304392074,
          4.304369658979196,
          4.771615582279513,
          1.61442237359045,
          2.125655455722191
        ]
      ]
    },
    {
      "fixture": "single",
      "scenario": "single",
      "build": "Public v0.2.26",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          27.84765625,
          27.90234375,
          27.859375
        ],
        [
          29.376953125,
          29.3291015625,
          29.361328125
        ]
      ]
    },
    {
      "fixture": "single",
      "scenario": "single",
      "build": "Public v0.2.26",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.11184425146765159,
          0.16552670445804532,
          0.14970367331425885
        ],
        []
      ]
    },
    {
      "fixture": "single",
      "scenario": "single",
      "build": "Upstream fork point",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          28.01171875,
          28.0078125,
          27.9609375
        ],
        [
          28.96875,
          28.9140625,
          29.072265625
        ]
      ]
    },
    {
      "fixture": "single",
      "scenario": "single",
      "build": "Upstream fork point",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.035968973262833076,
          0.0467089113882365,
          0.03349802299134708
        ],
        []
      ]
    },
    {
      "fixture": "single",
      "scenario": "single",
      "build": "Pre-Spec 12 PGO · GNU",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          22.32421875,
          22.5107421875,
          22.2919921875
        ],
        [
          25.2890625,
          25.291015625,
          25.330078125
        ]
      ]
    },
    {
      "fixture": "single",
      "scenario": "single",
      "build": "Spec 12 PGO · GNU",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          25.9599609375,
          25.4638671875,
          26.1513671875
        ],
        [
          30.033203125,
          29.78125,
          29.3916015625
        ]
      ]
    },
    {
      "fixture": "single",
      "scenario": "single",
      "build": "Spec 12 PGO · GNU",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.12956832884772873,
          0.10128765934011116,
          0.10082535903393534
        ],
        []
      ]
    },
    {
      "fixture": "single",
      "scenario": "single",
      "build": "Spec 12 PGO",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          23.58203125,
          23.25,
          23.265625
        ],
        [
          26.009765625,
          25.966796875,
          25.748046875
        ]
      ]
    },
    {
      "fixture": "single",
      "scenario": "single",
      "build": "Spec 12 PGO",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.032098363447591316,
          0.046855482078841104,
          0.04103544936016472
        ],
        []
      ]
    },
    {
      "fixture": "single",
      "scenario": "single",
      "build": "Spec 13 PGO",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          24.62109375,
          24.40234375,
          24.4609375
        ],
        [
          27.5,
          27.1220703125,
          27.2587890625
        ]
      ]
    },
    {
      "fixture": "single",
      "scenario": "single",
      "build": "Spec 13 PGO",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.034449154496706755,
          0.04193073047125309,
          0.03764497448258066
        ],
        []
      ]
    },
    {
      "fixture": "single",
      "scenario": "single",
      "build": "Spec 13 + 14 PGO",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          25.66796875,
          25.24609375,
          25.56640625
        ],
        [
          28.283203125,
          27.6611328125,
          28.0205078125
        ]
      ]
    },
    {
      "fixture": "single",
      "scenario": "single",
      "build": "Spec 13 + 14 PGO",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.051638544811464654,
          0.039992280563209026,
          0.03766103438365252
        ],
        []
      ]
    },
    {
      "fixture": "single",
      "scenario": "single",
      "build": "HPA-default PGO",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          25.078125,
          25.03125,
          25.046875
        ],
        [
          27.6943359375,
          27.6611328125,
          27.5947265625
        ]
      ]
    },
    {
      "fixture": "single",
      "scenario": "single",
      "build": "HPA-default PGO",
      "metric": "cpu",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          0.03695363722806079,
          0.035506882324596326,
          0.042478219516933306
        ],
        []
      ]
    },
    {
      "fixture": "single",
      "scenario": "single-cgroup",
      "build": "Public v0.2.26",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          6.1328125,
          6.1796875,
          6.13671875
        ],
        [
          12.19921875,
          11.98046875,
          12.20703125
        ]
      ]
    },
    {
      "fixture": "single",
      "scenario": "single-cgroup",
      "build": "Upstream fork point",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          6.24609375,
          6.2421875,
          6.18359375
        ],
        [
          12.19140625,
          12.0625,
          12.19140625
        ]
      ]
    },
    {
      "fixture": "single",
      "scenario": "single-cgroup",
      "build": "Spec 12 PGO · GNU",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          10.1875,
          9.76171875,
          10.07421875
        ],
        [
          26.6875,
          26.3125,
          25.96875
        ]
      ]
    },
    {
      "fixture": "single",
      "scenario": "single-cgroup",
      "build": "Spec 12 PGO",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          7.15625,
          6.94921875,
          7.1484375
        ],
        [
          14.546875,
          14.171875,
          14.30078125
        ]
      ]
    },
    {
      "fixture": "single",
      "scenario": "single-cgroup",
      "build": "Spec 13 PGO",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          8.0703125,
          8.109375,
          8.09765625
        ],
        [
          15.12890625,
          15.00390625,
          15.2734375
        ]
      ]
    },
    {
      "fixture": "single",
      "scenario": "single-cgroup",
      "build": "Spec 13 + 14 PGO",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          8.1875,
          7.8203125,
          8.078125
        ],
        [
          15.5,
          15.28515625,
          15.3828125
        ]
      ]
    },
    {
      "fixture": "single",
      "scenario": "single-cgroup",
      "build": "HPA-default PGO",
      "metric": "memory",
      "phases": [
        "Idle",
        "Peak"
      ],
      "samples": [
        [
          8.15625,
          8.16796875,
          8.12109375
        ],
        [
          15.5859375,
          15.375,
          15.57421875
        ]
      ]
    },
    {
      "fixture": "binary",
      "scenario": "size",
      "build": "Public v0.2.26",
      "metric": "size",
      "phases": [
        "Stripped",
        "Symbols retained"
      ],
      "bytes": [
        38225256,
        null
      ]
    },
    {
      "fixture": "binary",
      "scenario": "size",
      "build": "Upstream fork point",
      "metric": "size",
      "phases": [
        "Stripped",
        "Symbols retained"
      ],
      "bytes": [
        38487392,
        null
      ]
    },
    {
      "fixture": "binary",
      "scenario": "size",
      "build": "Pre-Spec 12 PGO · GNU",
      "metric": "size",
      "phases": [
        "Stripped",
        "Symbols retained"
      ],
      "bytes": [
        38756872,
        53072032
      ]
    },
    {
      "fixture": "binary",
      "scenario": "size",
      "build": "Spec 12 PGO · GNU",
      "metric": "size",
      "phases": [
        "Stripped",
        "Symbols retained"
      ],
      "bytes": [
        45769864,
        62125888
      ]
    },
    {
      "fixture": "binary",
      "scenario": "size",
      "build": "Spec 12 PGO",
      "metric": "size",
      "phases": [
        "Stripped",
        "Symbols retained"
      ],
      "bytes": [
        44065560,
        65142024
      ]
    },
    {
      "fixture": "binary",
      "scenario": "size",
      "build": "Spec 13 PGO",
      "metric": "size",
      "phases": [
        "Stripped",
        "Symbols retained"
      ],
      "bytes": [
        44655416,
        65818400
      ]
    },
    {
      "fixture": "binary",
      "scenario": "size",
      "build": "Spec 13 + 14 PGO",
      "metric": "size",
      "phases": [
        "Stripped",
        "Symbols retained"
      ],
      "bytes": [
        46359488,
        67906472
      ]
    },
    {
      "fixture": "binary",
      "scenario": "size",
      "build": "HPA-default PGO",
      "metric": "size",
      "phases": [
        "Stripped",
        "Symbols retained"
      ],
      "bytes": [
        46621632,
        null
      ]
    }
  ]
};
