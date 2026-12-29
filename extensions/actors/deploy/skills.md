# Approve a Goose skill for one review

[Español](skills.es.md) · [Worker image](worker.md) · [Connected review](review.md)

A skill is a short instruction the model can request by name. The site operator supplies the text. The requester selects names and an independent reviewer approves the exact contents by digest. The coordinator serves the text through the workspace MCP route. Loading a skill grants no additional tools, file access or execution rights.

## Build the worker

`goose-managed@1` runs the [pinned Goose 1.64.0 agent loop](../src/harness/goose/Cargo.toml) with a single coordinator-backed tool provider. The stock CLI (`goose@1`) still advertises its local loader with an empty catalog and remains disabled. The managed worker has no local skill directories, scripts, extensions or model credentials.

Prepare `$GOOSE_CONTEXT` with the three common [worker files](worker.md). Set `worker.json` to `{"bridge":"10.42.0.1:9443","harness":"goose-managed@1"}` using the enrolled bridge. From the repository root on a Linux builder matching the node, verify the release artifact against the approved build before packaging.

```sh
manifest=extensions/actors/src/harness/goose/Cargo.toml
target=$(dev/cargo --print-target)
dev/cargo build --locked --release --manifest-path "$manifest"
worker="${CARGO_TARGET_DIR:-extensions/actors/src/harness/goose/target}/$target/release/actors-goose-worker"
sha256sum "$worker"
install -m 0555 "$worker" "$GOOSE_CONTEXT/actors-goose-worker"
docker build -f extensions/actors/deploy/worker.Dockerfile --target goose-managed -t worker-goose "$GOOSE_CONTEXT"
```

## Enroll two skills and request one

Pin the image digest in `placement.image` before generating `review-site.json` in [review enrollment](review.md). From `extensions/actors`, change the site before installing it. Skills are separate from `snapshot.files`. Use only nonsensitive text. The coordinator ConfigMap contains the entire site collection.

```sh
jq '.review.harness = "goose-managed@1"
  | .review.tools += ["load_skill"]
  | .review.snapshot.skills = {
      "stock-check":"Check the approved stock constant before requesting the test.",
      "other-review":"This text is outside the selected skill set."
    }' review-site.json > goose-site.json
python3 -IB deploy/render.py trusted-http goose-site.json > goose-install.json
```

Install `goose-install.json` using the [trusted site procedure](README.md). Names must match `[a-z][a-z0-9-]{0,47}`. Enroll up to eight nonblank strings, each at most 2,048 bytes as a UTF-8 JSON string including quotes. Only tab and line endings are allowed as control characters. To omit skills entirely, leave out both `load_skill` and the skills map.

Prepare `draft.json` from [the review example](review.md). Request `load_skill` as a required tool. Include only the names needed for this run.

```sh
jq --argjson deadline "$(( $(date +%s) + 270 ))" '
  .requestKey = "goose-review-1" | .deadline = $deadline
  | .harness = "goose-managed@1" | .tools += ["load_skill"]
  | .skills = ["stock-check"] | .input = ("Load stock-check. " + .input)
' draft.json > goose-draft.json
```

Submit `goose-draft.json` to `POST /v1alpha1/access/preview` or `access_preview`. Verify that the tool schema lists only `stock-check`. Compare `intent.skills` with the SHA-256 of each approved canonical JSON string, including quotes and no trailing newline. Check `intent.snapshotDigest` as well. Submit the same body to `POST /v1alpha1/runs` and follow [independent approval](review.md). A changed skill needs a fresh approval. Omit both request fields for skills (`load_skill` in `tools` and the `skills` list) to hide the loader even on an enrolled site.

The model can request `{"name":"load_skill","arguments":{"name":"stock-check"}}`. The coordinator verifies the pending call and approved content before returning the text. Unknown names, extra arguments and paths are rejected. Treat results as untrusted input. The private transcript and [review export](review-export.md) can contain selected text. Skills stay outside the Git tree and offline build. See the [ARM64 trials](../../../bench/results/2026-12-28-spec17-connected/README.md#managed-goose).
