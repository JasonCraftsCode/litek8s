# Link a review Job to its build and simulated publication

[Español](review-timeline.es.md) · [Private export](review-export.md) · [Connected trial](../../../bench/results/2026-12-28-spec17-connected/README.md)

Run the [timeline reader](../src/environment/kvm/review_timeline.py) from the repository root. Keep the original requester response in a private directory. Set `REVIEW` and `REVIEW_PIN` to the path and independently recorded SHA-256 of the exact bytes. Set `SITE_RECORD` and `SITE_PIN` to the corresponding Pod observer JSON and its SHA-256. The observer's `exportSha256` must match the export. Use a trusted release executable and an independently verified Git binary.

```bash
umask 077
kvm=extensions/actors/src/environment/kvm
timeline=(python3 -B "$kvm/review_timeline.py" --actors "$ACTORS_BIN"
  --git "$git_executable" --git-sha256 "$git_pin"
  --review "$REVIEW" --review-sha256 "$REVIEW_PIN"
  --site "$SITE_RECORD" --site-sha256 "$SITE_PIN")
"${timeline[@]}"
```

The **D1-D2-only** result links the grant revision, restrictive parents, independent reviews, run, attempt, Pod, model receipts, patch, pending test request and cleanup. Principal references are deterministic hashes. The original identifiers, credentials, source, prompt, model output and patch text stay out of the report. Earlier exports lack reviewer identities and an approved Git base. Those fields remain null. The reader invokes `repository-stage` to inspect the exact diff in an isolated disposable repository. This grants no access and starts no tests.

To include D3 and D4, use the [paired trial](review-export.md#pair-with-the-fixed-offline-rust-recipe) for the **same export**. Set `PAIRED_RECORD` to the full paired JSON. Supply the reviewed manifest digest, independently recorded source and supervisor public keys and a trusted OpenSSL 3 executable. A six-boot audit summary, an unrelated successful build or a paired run without the export pin cannot fill the gap.

```bash
"${timeline[@]}" --paired "$PAIRED_RECORD" --approved "$PAIRED_PIN" \
  --source-key "$SOURCE_KEY" --supervisor-key "$SUPERVISOR_KEY" --openssl "$OPENSSL"
```

The **D1-D4-synthetic** result requires the [paired auditor](../src/environment/kvm/audit_repository.py) to verify signatures, inputs, approvals and receipt consistency. It compares both Git commits, blob hashes, patch and offset with the inspection. D3 records CPU, memory, outbound bytes, cost and destruction from the signed machine report. D4 shows the simulated branch and pull request separately, each with its own approval, operation and reconciled receipt. The pull request references the branch receipt. Projected charges are separate from measured charges.

The sequence follows dependencies. The observer summary records that the site verified ES256 signatures. It cannot reproduce those checks from digests alone. Model counts are provider observations for the whole connected attempt. Tool charges, network traffic and resource measurements absent from a record remain null. When present, the worker sample covers the Pod cgroup including the SDK and the last live eth0 transmit counter. It excludes the coordinator and model link. The connected budget and separate offline ceiling cover different grants. These records cannot establish a single bill, authorize publication or qualify a site.

Run the tests with `ACTORS_BIN` and `OPENSSL` exported. They use ephemeral signers, the actual connector and a simulated machine report.

```sh
python3 -B extensions/actors/src/environment/kvm/test_review_timeline.py
```
