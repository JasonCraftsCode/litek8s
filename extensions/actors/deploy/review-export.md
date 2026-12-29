# Inspect a connected review and request an offline trial

[Español](review-export.es.md) · [Development pilot](../PILOT.md)

## Pin the stock repository before launch

Use the trusted Git path and digest from the [repository trial](../PILOT.md#test-repository-operations). Run from the repository root. Start with a site that already has a [review configuration](review.md).

```sh
umask 077
dev/cargo run --release --locked --manifest-path extensions/actors/Cargo.toml -- \
  repository-snapshot --git "$git_executable" --git-sha256 "$git_pin" > stock.json
jq --slurpfile stock stock.json '.review += $stock[0]' site.json > site-with-stock.json
```

The connector creates a disposable bare Git repository from the fixed stock fixture and reads only `src/lib.rs` and `Cargo.toml` through the Git adapter. It checks the base commit and the snapshot digest before returning `repository` and `snapshot`. The lockfile and private fixture file stay outside the worker snapshot. Only `src/lib.rs` is editable. The command accepts no user checkout, remote or ref.

Render the new site and check that the launch preview pins `example/stock`, base `fcf76b04b589ef68a1c7da90818fbea99933a599` and the same `repository.snapshotDigest` as `stock.json`. Adding an [approved document](document.md) changes the full `snapshotDigest` and read catalog while preserving the Git digest. Inspect the model destination, payer, budget, tool paths and separate test approval before approving the run.

## Inspect without execution

Save the successful requester's private `GET /v1alpha1/runs/{id}` response as `REVIEW`. Use a private directory and `umask 077`. This file contains source text. Keep it out of logs, release artifacts and the worker image. Compare the response with the approved intent and inspect the diff. Record the SHA-256 of the **exact response bytes** as `REVIEW_PIN`. The export must fit in 64 KiB.

```sh
dev/cargo run --release --locked --manifest-path extensions/actors/Cargo.toml -- \
  repository-stage --git "$git_executable" --git-sha256 "$git_pin" \
  --review "$REVIEW" --review-sha256 "$REVIEW_PIN"
```

The connector requires a successful terminal result and verified cleanup with no unresolved model call. It verifies the intent, run, attempt, generation, snapshot including any approved reference and filtered catalog. It reconstructs the exact patch reference and any pending test request using the same workspace rules. It checks the original Git blobs, stages one unreferenced commit and verifies that the base ref stayed unchanged. The result includes the byte offset, old and new text, blob hashes and commit IDs. The disposable repository is deleted on return.

For a repository-bound export, both inspection and the paired trial verify the repository ID, snapshot digest and reconstructed Git base. A pending test must match the approved offline recipe, target and dependency scope. Earlier exports without a repository binding remain inspectable. Only the exact fixed stock inputs qualify for the paired trial.

Treat the response as untrusted data. Its digest identifies a particular copy. The connector cannot authenticate a saved file as a live coordinator decision. Inspection imports no rights, starts no test and cannot authorize publication.

## Pair with the fixed offline Rust recipe

Only the [synthetic stock inputs](../src/pilot/repository/stock.json) qualify for this trial. Use `source` as `src/lib.rs` and `manifest` as `Cargo.toml`, preserving all newlines. Allow edits to `src/lib.rs` alone. The exact change replaces `= 2;` with `= 3;`. The pending request must specify `rust-test@3`. The supervisor supplies the lockfile and dependencies separately. Other projects remain outside this build profile.

Follow the [x86_64 KVM setup](../PILOT.md#run-the-disposable-x86_64-kvm-trials). Add the export to **both** paired invocations.

```bash
paired+=(--review "$REVIEW")
python3 -B "$kvm/repository.py" "${assets[@]}" "${paired[@]}"
```

Check `manifest.reviewSha256` against `REVIEW_PIN` and review the whole new manifest before setting `PAIRED_PIN`. Then run the approved paired command and auditor from the pilot. Changing the export requires a new manifest review. The connector binds its digest to the new disposable repository grant and the source signer's challenge. Only the prequalified synthetic inputs can reach a guest. The signed machine report gates two separately simulated review decisions on the local test forge. No real branch, pull request or CI job is authorized.
