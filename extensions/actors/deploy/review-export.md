# Inspect a connected review and request an offline trial

[Español](review-export.es.md) · [Development pilot](../PILOT.md)

Save the successful requester's private `GET /v1alpha1/runs/{id}` response as `REVIEW`. Use a private directory and `umask 077`. This file contains source text. Keep it out of logs, release artifacts and the worker image. Compare the response with the approved intent and inspect the diff. Record the SHA-256 of the **exact response bytes** as `REVIEW_PIN`. The export must fit in 64 KiB.

## Inspect without execution

Use the trusted Git path and digest from the [repository trial](../PILOT.md#test-repository-operations). Run from the repository root.

```sh
dev/cargo run --release --locked --manifest-path extensions/actors/Cargo.toml -- \
  repository-stage --git "$git_executable" --git-sha256 "$git_pin" \
  --review "$REVIEW" --review-sha256 "$REVIEW_PIN"
```

The connector verifies the intent, run, attempt, generation, two-file snapshot and filtered catalog. It reconstructs the exact patch reference and any pending test request using the same workspace rules. It checks the original Git blobs, stages one unreferenced commit and verifies that the base ref stayed unchanged. The result includes the byte offset, old and new text, blob hashes and commit IDs. The disposable repository is deleted on return.

Treat the response as untrusted data. Its digest identifies a particular copy. The connector cannot authenticate a saved file as a live coordinator decision. Inspection imports no rights, starts no test and cannot authorize publication.

## Pair with the fixed offline Rust recipe

Only the [synthetic stock inputs](../src/pilot/repository/stock.json) qualify for this trial. Use `source` as `src/lib.rs` and `manifest` as `Cargo.toml`, preserving all newlines. Allow edits to `src/lib.rs` alone. The exact change replaces `= 2;` with `= 3;`. The pending request must specify `rust-test@3`. The supervisor supplies the lockfile and dependencies separately. Other projects remain outside this build profile.

Follow the [x86_64 KVM setup](../PILOT.md#run-the-disposable-x86_64-kvm-trials). Add the export to **both** paired invocations.

```bash
paired+=(--review "$REVIEW")
python3 -B "$kvm/repository.py" "${assets[@]}" "${paired[@]}"
```

Check `manifest.reviewSha256` against `REVIEW_PIN` and review the whole new manifest before setting `PAIRED_PIN`. Then run the approved paired command and auditor from the pilot. Changing the export requires a new manifest review. The connector binds its digest to the new disposable repository grant and the source signer's challenge. Only the prequalified synthetic inputs can reach a guest. The signed machine report gates two separately simulated review decisions on the local test forge. No real branch, pull request or CI job is authorized.
