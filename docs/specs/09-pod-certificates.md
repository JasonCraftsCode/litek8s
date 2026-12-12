# Spec 09: Pod certificates and ClusterTrustBundles (road to Agent Substrate)

- Priority: P1
- Status: Implemented (phases 1-3); phase 4 is a report
- Depends on: none
- Benefits from: `05-sandbox-isolation`

## Context

[Agent Substrate](https://ate.dev) (repo `github.com/agent-substrate/substrate`, k8s.io/api v0.37) runs
agents that spend most of their time idle. It suspends and resumes them
in under 500 ms inside gVisor sandboxes or microVMs. The goal was to run
agents-generator workloads on litek8s using Substrate.

Before this work, installation failed on litek8s (API v1.33). Its components
(ate-api-server, ate-controller, atelet, the router and atenet egress) mount
`projected` volumes using `podCertificate` and `clusterTrustBundle` sources.
The `podcertcontroller` signs `PodCertificateRequest` objects. Upstream this
requires the `ClusterTrustBundle`, `ClusterTrustBundleProjection` and
`PodCertificateRequest` feature gates and `certificates.k8s.io/v1beta1`.
The kind setup enables these in `hack/create-kind-cluster.sh`. The original
litek8s error was

```
strict decoding error: unknown field "spec.volumes[0].projected.sources[0].podCertificate"
```

What Substrate uses (checked in its code):

- `certificates.k8s.io/v1beta1` for `PodCertificateRequest` (informer + `UpdateStatus`, or v1 if available) and `ClusterTrustBundle` (informer, `fieldSelector=metadata.name=...`, server-side apply from `egressmitmtrust_controller`).
- It reads the public key from `spec.stubPKCS10Request` and, if missing, `spec.pkixPublicKey`.
- Pods with `podCertificate` `keyType: ECDSAP256`; the CAs of its signers are ED25519 / ECDSAP256.

## Objectives

1. **API**: serve `ClusterTrustBundle` (cluster-scoped) and `PodCertificateRequest` (namespaced, with `/status`) on `certificates.k8s.io` `v1` and `v1beta1`, with upstream 1.37 validation that matters for security (see below).
2. **Pod schema**: accept `podCertificate` and `clusterTrustBundle` sources in `projected` volumes (strict decoding, protobuf, OpenAPI) and validate them as upstream.
3. **Node (kubelet)**: materialize them as the kubelet: generate the key, create a PCR linked to the pod/node/service account, wait for the external signer, write the files, renew before expiry; write the trust bundles selected as normalized PEM.
4. **Report** of what else the gVisor Substrate worker needs on crun nodes (without building device plugins or KVM).

## Non-goals

- Own `kubernetes.io/*` signers (upstream also does not implement `kube-apiserver-client-pod`).
- The `attest` permission check on the signer when writing a `ClusterTrustBundle` with `signerName` (upstream makes it in admission; here it is in RBAC normal on the resource). Noted as difference.
- Keys RSA and ECDSA P-521 in the node: `ring` does not generate them. The API accepts them; the node responds with a clear error. Substrate doesn't use them.

## Design

### Vendored schemas

- `proto/k8s.io/api/certificates/v1` and `.../v1beta1`: `generated.proto` of `kubernetes/api` v0.37.2.
- `proto/k8s.io/api/core/v1/generated.proto`: is maintained in 1.33 and only `PodCertificateProjection` and `VolumeProjection.podCertificate = 6` are added (text of v0.37.2). README documents it.
- `openapi/swagger.json`: `io.k8s.api.certificates.v1{,beta1}.*` definitions of ClusterTrustBundle / PodCertificateRequest and `io.k8s.api.core.v1.PodCertificateProjection` are added, and `io.k8s.api.core.v1.VolumeProjection` are replaced, all of upstream v1.37.

### Registration

`registry.rs`: `ClusterTrustBundle` and `PodCertificateRequest` in `v1` (preferred) and `v1beta1`. The same stored object; when served as `v1` the fields that v1 does not have are removed (`spec.pkixPublicKey`, `spec.proofOfPossession`).

### Validation (`src/kube/certificates.rs`, minimum DER in `src/kube/x509.rs`)

ClusterTrustBundle:
- Optional `spec.signerName` with `dominio/ruta` format; immutable. If it is, the name must start with the signer with `/` → `:` plus `:`; if it is not there, the name cannot have that prefix.
- `spec.trustBundle`: Required, ≤ 1 MiB, only PEM `CERTIFICATE` blocks without headers, each valid X.509 with basicConstraints CA, without duplicates.

PodCertificateRequest (create):
- `signerName` qualified; `podName`, `podUID`, `serviceAccountName`, `serviceAccountUID`, `nodeName`, `nodeUID` required.
- `maxExpirationSeconds`: default 86400; 3600 to 7862400 (≤ 86400 for `kubernetes.io/*`).
- Key: exactly one of `stubPKCS10Request` (CSR PKCS#10 with verified signature) or `pkixPublicKey` + `proofOfPossession` (signature of `podUID`: Ed25519 on bytes, ECDSA on its SHA-256). Types: RSA3072/4096, ECDSA P256/P384/P521, ED25519. `ring` does not verify P-521 or RSA-PSS signatures: these requests are rejected (Substrate uses P256).
- `unverifiedUserAnnotations`: keys with domain prefix, ≤ 256 KiB in total.
- Pod, node and service account consistency is checked for node requests
  (NodeRestriction). Other authorized clients may name a nonexistent pod.
  The Substrate CLI does this to request a client certificate. On litek8s,
  the hub fills in the pod, service account and node from the store, so
  agents can obtain certificates only for their own pods.
- `spec` immutable in updates.

PodCertificateRequest (`/status`):
- Conditions `Issued`, `Denied`, `Failed`: at most one, with `status: "True"`; once set it is not removed.
- `Issued` requires `certificateChain` (valid PEM certificate chain), `notBefore`, `notAfter`, `beginRefreshAt`; `notBefore`/`notAfter` equal to those of the leaf certificate; the public key of the leaf certificate is that of the request; life between 3600 s and `maxExpirationSeconds`; `beginRefreshAt` between `notBefore` and `notAfter - 10min`. All are immutable once set.

Pod (`projected.sources[*]`):
- `podCertificate`: Qualified `signerName`, `keyType` of the enum, `maxExpirationSeconds` in range, `credentialBundlePath` or (`keyPath` and `certificateChainPath`), relative paths without `..`, not repeated; `userAnnotations` as above.
- `clusterTrustBundle`: `path` mandatory; `name` or `signerName` (exclusive); `labelSelector` only `signerName`.

### Node

Agent connection ↔ server (`protocol.rs`, `hub.rs`): the agent already requests objects with `Get`. Three "resources" of that RPC are added, all limited to pods of that node on the server:

- `clustertrustbundles`: `name` is the projection in JSON; it responds `{"bundles": [...]}`.
- `podcertificaterequests` reads a namespaced PCR only when its `nodeName` matches the agent.
- `podcertificaterequests/create` fills in `nodeName`, `nodeUID`, `podUID` and the service account from the actual pod on the node. The server creates the PCR through the usual validation and watch path.

The hub forwards changes from `clustertrustbundles` as `ObjectChanged`; pods that project some rewrite the volume.

`agent/podcert.rs`: status by (pod, volume, source), persistent in `<root>/pods/<uid>/podcerts/<volumen>-<i>.json` (0600) to survive agent restarts:

1. With no certificate or pending request, generate a P256, P384 or ED25519 key in PKCS#8 and create the PCR with `stubPKCS10Request`. Like the kubelet, use the empty CSR form. Upstream requires exactly one key form. The volume reports "waiting for PodCertificateRequest ... to be issued" and the Pod remains in ContainerCreating while the node retries every 2 s.
2. When issued, save the key, chain and timestamps. Report `Denied` or `Failed` and retry on the next cycle.
3. After `beginRefreshAt` or halfway through the lifetime if omitted, generate a new key pair and PCR. Keep serving the current certificate during renewal.
4. Write `credentialBundlePath` (key and chain) or `keyPath` and `certificateChainPath`. Permissions follow `defaultMode` and default to 0600.

The pod worker schedules `prepare_volumes` at the next renewal or in 5 s
while renewal is pending. Removing the pod deletes its state. PCRs have an
ownerReference to the pod.

## Tests

- Unit: x509/DER, CTB/PCR/pod validations, key generation + verifiable CSR, PEM normalization.
- `tests/kube_apiserver.rs`: pod with both sources accepted (strict JSON); CTB/PCR by v1 and v1beta1; rejections; `/status` flow with a test signer.
- Agent: `podcert` with a fake client who acts as a signer: written files, renewal, denied request.

## Phase 4: gVisor worker report

See `docs/substrate.md` (capabilities gaps, seccomp/AppArmor `Unconfined`, nested cgroups, hostPaths and device plugins in crun nodes).

## Decisions taken

- Serve v1 and v1beta1 on the same object, without conversion except to remove the two fields of v1beta1.
- Pod/node/SA coherence only for nodes (hub), as upstream; the API accepts other clients (corrected after testing Substrate: `kubectl ate proxy` asks for a certificate without pod).
- Status of the certificate on disk per pod to not regenerate keys in each restart of the agent.

## Recommended next step

Install Substrate on a litek8s cluster with crun Linux nodes and resolve the outstanding issues of the phase 4 report (device plugins `ate.dev/*`, cgroup v2 nested).
