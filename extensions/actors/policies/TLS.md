# Require hybrid TLS for a private actor hop

[Español](TLS.es.md) · [Issuer credentials](ISSUER.md) · [Transport tests](../tests/transport.rs)

Set `"tlsProfile": "hybridOnly"` in the JSON transport file selected by `tlsConfig`. Apply it to each listener where the requirement holds. A coordinator uses the same profile for its management and internal listeners. Separate inventory, connector and bridge listeners have their own files. The default `standard` profile accepts the [rustls AWS-LC default groups](https://docs.rs/rustls/latest/rustls/crypto/aws_lc_rs/static.DEFAULT_KX_GROUPS.html), including classical groups. Both profiles require TLS 1.3 and client certificates.

The strict profile retains only [X25519MLKEM768](https://docs.rs/rustls/latest/rustls/crypto/aws_lc_rs/kx_group/static.X25519MLKEM768.html). Preflight fails if that group is unavailable. A peer offering only classical groups fails during the handshake. A missing or unrecognized negotiated group closes the connection before HTTP. The embedded router cannot enforce a handshake and refuses the strict profile.

Use `api::hybrid_client_config(ca, cert, key)` for a Rust client that must also reject a classical-only server. Supply the actor CA, client certificate chain and private key in PEM files. The helper returns a rustls client configuration restricted to that group and TLS 1.3. The caller still needs to constrain its destination, proxy settings, redirects and timeouts. The [integration test](../tests/transport.rs) shows how to use it with reqwest. Ordinary clients can connect if they support the group. A successful connection alone does not prove a client would refuse a downgrade elsewhere.

## Inspect the hop

The coordinator preflight report lists `transport.tlsVersion`, `transport.tlsProfile` and `transport.keyExchangeGroups`. With the strict setting expect `"1.3"`, `"hybridOnly"` and `["X25519MLKEM768"]`. These fields describe configuration. The built-in listener also reports the group it negotiated in the response header `x-actor-tls-group`. Compare it with the client's local TLS observation. This header supplies diagnostics only. Never use it for authorization or as proof of a hop beyond a TLS terminator.

```sh
dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --test transport hybrid_ -- --nocapture
```

The loopback tests compare both sides of a single authenticated connection, including a mixed client offer with X25519 first. They verify the standard listener can negotiate X25519 and both strict endpoints reject peers limited to X25519. They also exercise direct HTTP and MCP with separate actor identities.

This profile covers key establishment on the selected connection. Qualify every proxy leg, external issuer, database and downstream client separately. The tests use disposable classical certificates. Keep certificate, token, artifact, audit and backup signature verification and key rotation in separate inventories. The [issuer trial](../trials/identity/README.md) exercises unsupported token signatures independently.
