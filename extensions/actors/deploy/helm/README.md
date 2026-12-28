# Private Helm 4 trial

[Español](README.es.md) · [Site setup](../README.md)

The optional host adapter manages a single administrator-selected `actor-setting` release. It supports the bundled chart, one private ConfigMap, the approved values file and eight named Helm Secret slots. It refuses hooks, other templates, unexpected history and writes outside this scope. Use it only with an unshared setting, an independent owner and an enforced admission policy. Keep it disabled on unsupported sites. Neither the coordinator nor the runner receives Helm credentials.

## Local verification

Use Python 3.9+ with TLS 1.3, OpenSSL and the Helm 4.0.0 binary from a verified archive. `HELM` is the absolute binary path and `PIN` its independently checked SHA-256. The Linux amd64 archive digest is `c77e9e7c1cc96e066bd240d190d1beed9a6b08060b2043ef0862c4f865eca08f`. Run from the repository root.

```sh
dev/cargo build --locked --manifest-path extensions/actors/Cargo.toml --bin helm-adapter
cd extensions/actors
ADAPTER="$PWD/target/debug/helm-adapter"
python3 -IB tests/site/helm_plan.py --binary "$HELM" --sha256 "$PIN"
python3 -IB tests/site/helm_trial.py --binary "$HELM" --sha256 "$PIN" --adapter "$ADAPTER"
```

Helm uses a disposable local API with a fresh kubeconfig, no plugins and an exact private snapshot. The second test also runs the binary against an mTLS storage fixture. It checks independent signatures, named writes, stale resource versions, installation and namespace replacement, sibling isolation, revocation and a lost response. The two local tests cannot qualify cluster admission.

## Disposable cluster

Use only a single-server fixture with enforced RBAC, a loopback TLS 1.3 API and a separately checked kubeconfig, context and cluster UID. Reserve `actors-jobs` for the runner. Create an empty `actors-helm-trial` namespace labeled `actors.litek8s.dev/trial=helm-v4`. Record both namespace UIDs independently. Keep all other reconcilers stopped and prevent workload use of the setting. Install `west` directly before starting the extension and `east` directly after startup. Use the same flags for each, replacing `RELEASE` with its name.

```sh
"$HELM" install "$RELEASE" "$PWD/deploy/helm/chart" --namespace actors-helm-trial \
  --kubeconfig "$FIXTURE_CONFIG" --kube-context "$FIXTURE_CONTEXT" --server-side=false \
  --no-hooks --set private=synthetic-test-value-never-export
"$ADAPTER" render --namespace actors-helm-trial --release west --runner-namespace actors-jobs > "$PLAN"
```

Review the plan and install it once with `kubectl create -f "$PLAN"` on that pinned fixture. Do not use client-side apply. The newly reserved empty Secrets must have no annotations or owner labels. Provision a separate client certificate with CN `actor-helm.actors-helm-trial.west` and no privileged groups. Concatenate the certificate and key in a private PEM. Set `INSTALLATION` to the UID of Secret `sh.helm.release.v1.west.v1`, a literal dot, then the UID of ConfigMap `west-setting`. Use absolute paths and a fresh private state directory.

The following test **changes west**. Use it only after independently confirming exclusive control, a dedicated fixture with no consumers and no alternate writer or admission mutations. It requires an actual admission denial before issuing a synthetic handoff. It verifies actor and adapter permissions, upgrades, rolls back and then revokes the grant with an uninstall queued. It leaves the release running and retains the operator journal. It creates disposable test keys. Never reuse them on another site.

```sh
python3 -IB tests/site/helm_live.py --kubeconfig "$FIXTURE_CONFIG" --context "$FIXTURE_CONTEXT" \
  --cluster-uid "$CLUSTER_UID" --namespace-uid "$APP_UID" --runner-uid "$JOBS_UID" \
  --installation-uid "$INSTALLATION" --exclusive-fixture actors-helm-trial \
  --identity "$WRITER_PEM" --ca "$API_CA" --state "$NEW_STATE" \
  --binary "$HELM" --sha256 "$PIN" --adapter "$ADAPTER"
```

## Host boundary

Keep the adapter binary, helper, chart, Python, credentials, config and journal under operator control. Restrict the host to a single writer and one journal per release. The [live trial](../../tests/site/helm_live.py) builds the exact config. Local `admin --config FILE --request FILE` accepts `{"audit":{}}`, `{"fence":{}}` or a `set` object containing a grant and reason. Keep this entry point private. The actor-facing wrapper may only forward a signed token file to `actor --config FILE --token FILE`. It must fix the config path and return only the redacted response. Never grant shell or host filesystem access.

Use disjoint ES256 key sets for the policy and owner. The [private trial](../../tests/site/helm_trial.py) shows the complete claims and signatures. Tokens require `allow=true`, issuer `litek8s.dev/helm-policy` or `litek8s.dev/helm-owner`, sole audience `litek8s.dev/actors/helm-adapter`, issuance, activation and expiry within 120 seconds. The owner binds the exact handoff fence and attests stopped writers, a private setting and tested admission. The policy binds identity, tenant, installation and grant revision. Dispatch also requires the exact preview digest, operation, revision and a fresh approval ID. Revocation writes a tombstone. Drain any issued effects before restoring another writer.

The executor never forwards Helm requests. It verifies the complete private plan and performs UID and resource-version checked updates or deletions only. A pending revision is persisted before a change. A failed or uncertain write retains its journal hold. Do not replay, delete the journal or remove the guard. Keep the installation unavailable until an administrator verifies the final state and reconciles it through the [executor receipt interface](../../src/helm/lifecycle.rs). There is no automatic recovery of partially written releases. Retire the disposable site after collecting evidence.
