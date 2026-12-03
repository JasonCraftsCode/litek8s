# ARM64 workflow qualification

Both profiles ran the same stripped static musl PGO executable from Spec 13
revision `1e80735971d5f102289ea84c32c147424a2802bb`. Its SHA-256 is
`84bf2055478d0ead2fef55dd1f4778ca2ec6caebf9ad48e8d624add712fd8d53`.
All required workflows passed on both profiles.

| Profile | HPA controller | Score |
| --- | --- | ---: |
| [Bundled](bundled.md) | disabled | 92/100 |
| [Bundled with HPA](bundled-hpa.md) | builtin | 100/100 |

CPU and memory autoscaling account for the eight workflow points. The
HPA-enabled profile uses `--hpa-controller=builtin`. Both use built-in
networking and local storage with crun. The Kubernetes conformance suite
has its own qualification record. [Workflow fixture](../../../../docs/specs/12-workflow-baseline.md)
