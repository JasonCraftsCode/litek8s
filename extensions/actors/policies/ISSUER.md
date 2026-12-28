# Supplement private mTLS with issuer credentials

[Español](ISSUER.es.md) · [Directory enrollment](GOVERNANCE.md) · [Registration example](issuer.example.json) · [Rauthy trial](../trials/identity/README.md) · [Hybrid TLS](TLS.md)

Use the optional `issuer` setting on a new `management` tenant with a [local directory](directory.example.json). Copy the example object into that setting. Replace all names and audiences with the reviewed site values. The journal pins the registration. A restart with it removed or changed fails.

Keep issuer acquisition and actor authorization separate. Register a public authorization-code client with PKCE for people. Permit only the API and MCP resources on this client. Leave the default audience empty. Use a separate Kubernetes client. Confirm at the issuer and cluster that a credential cannot cross the boundary, even through another cluster authentication method. An operator-supplied allowlist alone cannot establish this property. Brokered login, token exchange, service tokens and unsupported signature algorithms are disabled on this interface.

Every requester and reviewer call requires both its own pinned client certificate and a signed `Authorization: Bearer` access token of type `at+jwt` or `application/at+jwt`. The verified issuer subject must map to the same person, tenant and role as the client certificate. Email and token group claims supply no permissions. The API and MCP require separate, single-audience tokens, including MCP initialization. Use `actors.read` for reads, `actors.propose` for previews and proposals and `actors.review` for review decisions. A reviewer also needs the configured `acr`, a `webauthn` method and `auth_time` less than 300 seconds ago. Existing local assurance, independence and review rules still apply. Operator, owner, recovery and audit credentials remain separately pinned mTLS credentials.

For a provider that restricts scope punctuation, set `scopeFormat` to `colon` in the registration. This selects `actors:read`, `actors:propose` and `actors:review` and permits the standard `groups` scope. Group claims still grant nothing. The default remains `dot`. A token combining both formats fails verification.

## Publish a full snapshot

A trusted site component obtains the issuer's current public JWKS and the complete, authoritative enrollment list. Authenticate its source independently. Replace `snapshotFile` atomically in an operator-only directory. Its path is relative to the coordinator configuration. Do not place private keys, access tokens or client secrets in that file. The following shape uses placeholders for the actual key set and Unix times.

```json
{
  "issuer": "https://identity.example/auth/v1",
  "tenant": "north",
  "revision": 1,
  "observedAt": 1900000000,
  "jwks": {"keys": []},
  "members": [
    {"subject":"issuer-sub-1","actor":"user/customer","role":"requester","groups":["group/assistants"],"validSince":1899999900},
    {"subject":"issuer-sub-2","actor":"user/reviewer","role":"reviewer","groups":[],"validSince":1899999900}
  ]
}
```

Supply the actual public verification keys. Increase the revision on each refresh, including key rotation. Keep `validSince` stable until a change requires revoking older tokens. Omit suspended logins. Group access requires both issuer membership and a reviewed local path. The service observes the file at startup and on protected calls. Changed membership cancels unissued work, withdraws pending changes and invalidates old approvals across the tenant. Refreshing keys alone leaves membership intact. A replayed revision with different content, an older feed or an expired observation blocks dependent access. The configured freshness bounds must each be 1–300 seconds.

Preflight checks the current file, including audience separation, roles and freshness. The two loopback sites and synthetic signed-token tests run with `dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --test tenants`. They test the resource server. The issuer's sign-in flow, automatic discovery and publication of trusted snapshots remain site responsibilities. Qualify the actual provider and the cluster separately before enabling shared sign-in.
