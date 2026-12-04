# Conformance: arm64-unchanged

**436/462 passed** (26 failed, 0 skipped, 0 missing)

**Qualification failed**

- Suite version: v1.37.3
- Revision: 5e3332fc440edd86df1f4e0ffa89d8fee2098add
- Build flags: Rust 1.90.0 Alpine aarch64-unknown-linux-musl, cargo build --release --locked, LITEK8S_RELEASE=1, CARGO_PROFILE_RELEASE_STRIP=symbols
- Client platform: linux-arm64
- Runtime: crun
- Network profile: bundled-wireguard
- Node count: 3
- Node platforms: linux-arm64
- Seed: 137003
- Parallel workers: 2
- Serial workers: 1
- Focus: \[Conformance\]
- Seconds: 3155
- Parallel selection: 433
- Serial selection: 29
- Exit codes: parallel=1, serial=1

## Run errors

- parallel process exited 1
- parallel JUnit: SuiteSucceeded is missing or false
- serial process exited 1
- serial JUnit: SuiteSucceeded is missing or false

| SIG | passed | failed | skipped | missing |
|---|---:|---:|---:|---:|
| api-machinery | 94 | 6 | 0 | 0 |
| apps | 59 | 1 | 0 | 0 |
| architecture | 1 | 0 | 0 | 0 |
| auth | 23 | 4 | 0 | 0 |
| cli | 17 | 0 | 0 | 0 |
| instrumentation | 4 | 0 | 0 | 0 |
| network | 45 | 2 | 0 | 0 |
| node | 92 | 12 | 0 | 0 |
| scheduling | 11 | 0 | 0 | 0 |
| storage | 90 | 1 | 0 | 0 |

## Failed (26)

- (parallel) [sig-api-machinery] MutatingAdmissionPolicy [Privileged:ClusterAdmin] should mutate a Deployment [Conformance]\
  [FAILED] create policy: the server could not find the requested resource
- (parallel) [sig-api-machinery] MutatingAdmissionPolicy [Privileged:ClusterAdmin] should mutate a Deployment with annotations [Conformance]\
  [FAILED] create policy: the server could not find the requested resource
- (parallel) [sig-api-machinery] MutatingAdmissionPolicy [Privileged:ClusterAdmin] should support MutatingAdmissionPolicy API operations [Conformance]\
  [FAILED] expected mutatingadmissionpolicies, got []v1.APIResource{v1.APIResource{Name:"mutatingwebhookconfigurations", SingularName:"mutatingwebhookconfiguration", Namespaced:false, Group:"", Version:"", Kind:"MutatingWebhookConfiguration", Verbs:v1.Verbs{"create", "delete", "deletecollection", "get
- (parallel) [sig-api-machinery] MutatingAdmissionPolicy [Privileged:ClusterAdmin] should support MutatingAdmissionPolicyBinding API operations [Conformance]\
  [FAILED] expected mutatingadmissionpolicybindings, got []v1.APIResource{v1.APIResource{Name:"mutatingwebhookconfigurations", SingularName:"mutatingwebhookconfiguration", Namespaced:false, Group:"", Version:"", Kind:"MutatingWebhookConfiguration", Verbs:v1.Verbs{"create", "delete", "deletecollection"
- (parallel) [sig-api-machinery] OrderedNamespaceDeletion namespace deletion should delete pod first [Conformance]\
  [FAILED] namespace nsdeletetest-5425 has not been processed by namespace controller: namespace nsdeletetest-5425 was deleted unexpectedly
- (parallel) [sig-api-machinery] StorageVersionMigration CRUD Tests storagemigration.k8s.io/v1 StorageVersionMigration [Conformance]\
  [FAILED] get resource API: the server could not find the requested resource
- (parallel) [sig-auth] PodCertificateRequest API [Privileged:ClusterAdmin] should support PodCertificateRequest API operations [Conformance]\
  [FAILED] patch application/json-patch+json namespaced resource "podcertificaterequests" status: path `/status` does not exist
- (parallel) [sig-auth] [FeatureGate:ClusterTrustBundle] [FeatureGate:ClusterTrustBundleProjection] should be able to mount a single ClusterTrustBundle by name [MinimumKubeletVersion:1.37] [Conformance]\
  [FAILED] expected pod "pod-projected-ctb-abae644d-9f5f-422a-a973-5a6c7dc10d6b" success: Told to stop trying after 2.005s.
- (parallel) [sig-auth] [FeatureGate:ClusterTrustBundle] [FeatureGate:ClusterTrustBundleProjection] should be capable to mount multiple trust bundles by signer+labels should start if only signer name and explicit label selector matches nothing + optional=true [MinimumKubeletVersion:1.37] [Conformance]\
  [FAILED] expected pod "pod-projected-ctb-789864ff-0802-43f1-b2d6-8b203140e118" success: Told to stop trying after 2.004s.
- (parallel) [sig-auth] [FeatureGate:ClusterTrustBundle] [FeatureGate:ClusterTrustBundleProjection] should be capable to mount multiple trust bundles by signer+labels should start if only signer name and nil label selector + optional=true [MinimumKubeletVersion:1.37] [Conformance]\
  [FAILED] expected pod "pod-projected-ctb-72fcd4e2-b0ff-4491-9514-210e5d92add2" success: Told to stop trying after 2.004s.
- (parallel) [sig-network] EndpointSlice should support a Service with multiple endpoint IPs specified in multiple EndpointSlices [Conformance]\
  [FAILED] error running /tmp/litek8s-conformance-xlyhw1hl/kubernetes/test/bin/kubectl --server=https://kubernetes.default.svc:6443 --kubeconfig=/home/bench/spec13-conformance/kubeconfig --namespace=endpointslice-207 exec pause-pod-0 -- /bin/sh -x -c curl -q -s --max-time 30 10.43.0.11:80/hostname:
- (parallel) [sig-network] EndpointSlice should support a Service with multiple ports specified in multiple EndpointSlices [Conformance]\
  [FAILED] error running /tmp/litek8s-conformance-xlyhw1hl/kubernetes/test/bin/kubectl --server=https://kubernetes.default.svc:6443 --kubeconfig=/home/bench/spec13-conformance/kubeconfig --namespace=endpointslice-772 exec pause-pod-0 -- /bin/sh -x -c curl -q -s --max-time 30 10.43.0.11:80/hostname:
- (parallel) [sig-node] ImageVolume should succeed with pod and pull policy of Always [LinuxOnly] [MinimumKubeletVersion:1.35] [Conformance]\
  [FAILED] failed to execute command in pod test-pod, container test-container: command terminated with exit code 1: command terminated with exit code 1
- (parallel) [sig-node] Pod InPlace Resize Container burstable pods - extended 6 containers - various operations performed (including adding limits and requests) [MinimumKubeletVersion:1.34] [Conformance]\
  [PANICKED] Test Panicked
- (parallel) [sig-node] Pod InPlace Resize Container burstable pods - extended resize with equivalents [MinimumKubeletVersion:1.34] [Conformance]\
  [PANICKED] Test Panicked
- (parallel) [sig-node] Pod InPlace Resize Container resize pod via the replace endpoint [MinimumKubeletVersion:1.34] [Conformance]\
  [PANICKED] Test Panicked
- (parallel) [sig-node] Pods Extended (pod generation) Pod Generation custom-set generation on new pods and graceful delete [Conformance]\
  [FAILED] Expected
- (parallel) [sig-node] Pods Extended (pod generation) Pod Generation issue 500 podspec updates and verify generation and observedGeneration eventually converge [MinimumKubeletVersion:1.34] [Conformance]\
  [FAILED] Timed out after 300.005s.
- (parallel) [sig-node] Pods Extended (pod generation) Pod Generation pod generation should start at 1 and increment per update [MinimumKubeletVersion:1.34] [Conformance]\
  [FAILED] Timed out after 20.001s.
- (parallel) [sig-node] [DRA] CRUD Tests resource.k8s.io/v1 DeviceClass [Conformance]\
  [FAILED] get resource API: the server could not find the requested resource
- (parallel) [sig-node] [DRA] CRUD Tests resource.k8s.io/v1 DeviceTaintRule [Conformance]\
  [FAILED] get resource API: the server could not find the requested resource
- (parallel) [sig-node] [DRA] CRUD Tests resource.k8s.io/v1 ResourceClaim [Conformance]\
  [FAILED] get resource API: the server could not find the requested resource
- (parallel) [sig-node] [DRA] CRUD Tests resource.k8s.io/v1 ResourceClaimTemplate [Conformance]\
  [FAILED] get resource API: the server could not find the requested resource
- (parallel) [sig-node] [DRA] CRUD Tests resource.k8s.io/v1 ResourceSlice [Conformance]\
  [FAILED] get resource API: the server could not find the requested resource
- (parallel) [sig-storage] VolumeAttributesClass [FeatureGate:VolumeAttributesClass] should run through the lifecycle of a VolumeAttributesClass [Conformance]\
  [FAILED] failed to create the requested VolumeAttributesClass: the server could not find the requested resource
- (serial) [sig-apps] Daemon set should update pod when spec was updated and update strategy is RollingUpdate [Conformance] [Serial]\
  [FAILED] Expected
