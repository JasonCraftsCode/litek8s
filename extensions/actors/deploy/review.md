# Run a connected review in a trusted Job

[Español](review.es.md) · [Site deployment](README.md) · [Worker images](worker.md) · [Offline handoff](review-export.md)

Use a disposable, enrolled `shop-8` site. This profile runs one pinned Rig or Pi SDK with a private, zero-charge model. The coordinator owns the transcript, checks the tool calls and holds the model credential. Agentgateway authenticates each worker request. The worker has no cluster API token, model credential, checkout, terminal or permission to run tests. Host enforcement and the independent verifier are still required.

## Enroll the image and route

Drain existing work before changing placement. Build the [adapter image](worker.md), pin its digest in `placement.image` and install the matching gateway CA. Set `review` on the site used by [render.py](render.py) for `trusted-http`. This selects a dedicated review worker instead of the inventory worker. Use a separate site for concurrent inventory Jobs. The renderer still requires the existing inventory service and its independent delivery and reconciliation identities.

Set `git_executable` and `git_pin` to the [approved absolute Git path and SHA-256](../PILOT.md#test-repository-operations). The connector creates a disposable bare repository, reads the two allowed blobs and checks the base commit. The following command prepares the two public synthetic files for the offline stock recipe. Run it in `extensions/actors` after preparing the normal site file, including the actual bridge enrollment and worker digest.

```sh
umask 077
target/release/litek8s-actors repository-snapshot --git "$git_executable" --git-sha256 "$git_pin" > stock-base.json
jq --slurpfile stock stock-base.json '
  .review = {harness:"rig@1", image:.placement.image,
    owner:"user/mira", requester:"user/ana", modelAddress:"10.42.0.1:19447",
    tools:["read_file","propose_patch","request_test"],
    repository:$stock[0].repository, snapshot:$stock[0].snapshot}
' site.json > review-site.json
python3 -IB deploy/render.py trusted-http review-site.json > review-install.json
```

Render and install with the normal [trusted site procedure](README.md). Use only disposable, nonsensitive text. The snapshot is present in the coordinator ConfigMap and the private journal contains inputs, outputs and the tool transcript. Each of the two files must fit in 4 KiB of JSON. Only one path accepts an edit. A [separately approved documentation import](document.md) can occupy the read-only slot in a different snapshot. Omit the stock `repository` pin for that separate review. That snapshot is ineligible for the stock build.

Install `model-ca.pem` and `model-client.pem` (client leaf followed by its private key) in the coordinator TLS Secret. The renderer allows TCP to one private IPv4 address and port only from the coordinator. Use a distinct model identity and origin. The server certificate must cover the IP. The [test model](../tests/site/review_model.py) implements the pinned, nonstreaming `POST /v1/chat/completions` profile. It must enforce zero charges, up to 32,768 prompt tokens and 2,048 completion tokens per turn. The coordinator allows eight turns, verifies usage and retains an unresolved reservation after an uncertain response. No paid service, automatic provider retry or hosted tool is enabled.

## Preview and authorize

Enroll and accept the three site actors first. As the enrolled requester, submit this body to `POST /v1alpha1/access/preview` or the management MCP tool `access_preview`. Generate a deadline no more than 300 seconds ahead. Use the same body for `POST /v1alpha1/runs`. Only the latter stores a launch request.

```sh
jq -n --argjson deadline "$(( $(date +%s) + 270 ))" '{
  "requestKey": "review-1", "actor": "agent/support", "actorVersion": 1,
  "profile": "review", "harness": "rig@1", "deadline": $deadline,
  "input": "Read src/lib.rs, propose changing STOCK to 3 and request a reviewed test.",
  "tools": ["read_file", "propose_patch", "request_test"], "optionalTools": []
}' > draft.json
```

Omitting the harness selects the enrolled revision. Inspect the repository, base commit, payer, test scope, image, tool schemas, omitted options, snapshot digest, model destination, owner, zero-charge limit and expiry. An unsupported required capability stops the request before launch. An independent reviewer reads `GET /v1alpha1/requests/{runId}` and posts the exact revision and digest with `decision` set to `approve` or `refuse` at `/v1alpha1/requests/{runId}/decisions`. Every required vote must belong to a different eligible person. Changing the adapter requires new approval and a fresh Job.

The Pod uses the existing `/v1alpha1/operations` route. The coordinator releases the plan only after fresh host evidence matches the assignment and Pod. It verifies discovery, exact native aliases, parameters and the pending model call. Repeating an identical sequence returns the prior response. A conflict quarantines the attempt. Use `POST /v1alpha1/runs/{runId}/cancel` with `{"revision":1}` to revoke access and start cleanup.

As the requester, inspect `GET /v1alpha1/runs/{runId}`. Approval, worker result, provider usage, unresolved reservations and independently observed cleanup are separate fields. Wait for `assignment.phase` to be `cleaned` and `assignment.outcome` to be `succeeded`. For stock, a pending test requests the vendored dependencies and the x86_64 musl Rust target in a new offline guest. This request grants no execution rights. [Inspect and pin the export](review-export.md) for a separate disposable build. No external publication follows from a worker result.
