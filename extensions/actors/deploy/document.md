# Stage public documentation for a private review

[Español](document.es.md) · [Deployment](README.md) · [Independent controls](../../../docs/specs/17d-agent-environments.md#independent-controls)

An operator can import one reference as read-only text before approving a review. The Pod receives the text only through `read_file`. The model and worker have no fetch tool. Use a separate, clean task with no project mounts, actor credentials, browser state or private input. Restrict its network to the resolver and the approved documentation server.

## Approve one document

Independently check the public request, DNS addresses, server CA and expected file bytes. Put only those inputs into a JSON file of at most 32 KiB. This example uses a reserved address and placeholder pins so it cannot run unchanged.

```json
{
  "origin": "https://docs.example.org",
  "path": "/library/guide.txt",
  "addresses": ["192.0.2.7"],
  "caPem": "<one public CA certificate in PEM format>",
  "maxBytes": 2048,
  "sha256": "<64 lowercase hexadecimal digits for the exact response body>"
}
```

Use a lowercase DNS name, port 443 by default and a literal path with no escapes, query or fragment. Each path segment accepts letters, digits, dots, underscores and hyphens. Exclude traversal segments. Never derive a request from project text. The connector requires every resolver answer to match one of up to eight approved public IPv4 addresses. IPv6 and mixed answers are unsupported. It connects once to a checked address, verifies the peer address before sending, checks the certificate for the hostname with TLS 1.3 and sends a single GET. No redirects, cookies, proxies, uploads or retries are available.

Supply the independently approved SHA-256 of the **configuration file bytes** as `DOCUMENT_PIN`. A pin identifies the reviewed inputs. The operator controls who may authorize requests. Run the optimized `litek8s-actors` binary in the clean task.

```sh
umask 077
litek8s-actors document-stage --config document.json --approved "$DOCUMENT_PIN" > staged.json
```

The eight-second operation accepts a 200 response with a fixed Content-Length and uncompressed UTF-8 `text/plain`. The body must match its digest and fit both `maxBytes` (1–4094) and the 4096-byte JSON string limit. Only tabs and line breaks are allowed as control characters.

## Import into the review

In the private deployment environment, inspect `staged.json` as untrusted data. Check `source` against the approved request. Retain this provenance with the approval according to site policy. Add the approved text to the snapshot as a third, read-only file. Keep both project files and the `repository` pin.

```sh
umask 077
jq -e --slurpfile doc staged.json '
  select(($doc | length) == 1 and ($doc[0].files["docs/reference.txt"] | type == "string"))
  | select((.review.snapshot.files | length) == 2 and (.review.snapshot.files | has("docs/reference.txt") | not))
  | .review.snapshot.files["docs/reference.txt"] = $doc[0].files["docs/reference.txt"]
' site.json > site-with-document.json
```

Render the site and compare the snapshot digest and paths before approval. Confirm that `read_file` lists all three paths and `propose_patch` only lists the editable project file. Treat document instructions as untrusted data. A changed document requires a new fetch approval and review. The review digest and test request cover the document. The Git connector and offline build receive only the original two project files and the reviewed change.
