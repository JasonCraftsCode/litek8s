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

In the private deployment environment, inspect `staged.json` as untrusted data. Check `source` against the approved request. Retain this provenance with the approval according to site policy. Add `files["docs/reference.txt"]` as the second file in `review.snapshot.files`, replacing the previous read-only file. Keep the project file as `editable`. This example starts with an existing review site.

```sh
umask 077
jq --slurpfile doc staged.json '
  del(.review.repository) | .review.snapshot |= (
    select(.editable != "docs/reference.txt" and (.files[.editable] | type == "string"))
    | .files = {(.editable): .files[.editable], "docs/reference.txt": $doc[0].files["docs/reference.txt"]}
  )' site.json > site-with-document.json
```

Render the new site and preview the resulting snapshot digest and tool paths. Only approve an attempt after confirming that `read_file` lists the two paths and that `propose_patch`, if allowed, lists only the project file. Do not execute or follow instructions embedded in documentation. A changed document requires a new fetch approval and a new review. This two-file profile cannot also supply both fixed input files for the paired offline Rust build.
