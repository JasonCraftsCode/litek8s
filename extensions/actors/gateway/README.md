# Private inventory listener

[Español](README.es.md) · [Site plan](../deploy/README.md)

Use the [Agentgateway 1.8.1 release](https://github.com/agentgateway/agentgateway/releases/tag/v1.8.1) with the [standalone configuration](https://agentgateway.dev/docs/standalone/latest/reference/configuration/). The renderer checks the supplied binary digest, version and revision and asks the binary to validate the resulting configuration. Keep this binding separate from ordinary routes. An existing listener must be reconciled by its operator. Never overwrite an unrelated gateway configuration.

After confirming the bridge startup plan and immutable placement, mount a private directory with the bridge IP certificate and key (`listener.pem`, `listener.key`), a dedicated client chain and key (`agentgateway.pem`, `agentgateway.key`), `signer-ca.pem` and the cluster's public `cluster-jwks.json`. Keep the signer key and connector client identity outside that directory. Restrict key files to the service account. From the package root, using a verified binary and an independently trusted SHA-256 digest, run

```sh
umask 077
python3 -B gateway/configure.py --site "$SITE" --keys "$KEYS" --binary "$GATEWAY" --sha256 "$SHA256" > "$PRIVATE/listener.json"
"$GATEWAY" -f "$PRIVATE/listener.json"
```

Run the `bridge` command separately with the rendered `signerConfig`. Its transport file must use `purpose: "bridge"`, loopback `127.0.0.1:19444`, that single exact authority in `allowedHosts`, no origins and one pinned client of role `gateway` and subject `service/agentgateway`. Issue its server certificate for `localhost`. Keep listener and signer ports distinct. Authenticate the connector separately. The workload sends a projected bearer token and an ordinary JSON request. The proxy replaces headers and forwards the token only to the signer over mTLS. The signer checks the projection again against current keys and the live assignment. Only a short-lived request assertion reaches the connector. Standard Kubernetes tokens lacking the required Job claims fail closed. Disable the route if the cluster cannot provide those claims.

The [loopback test](../tests/common/agentgateway.rs) pins Linux x86_64 and macOS arm64 digests. It uses temporary credentials and a synthetic assignment. Run it with the corresponding release binary

```sh
ACTORS_AGENTGATEWAY="$GATEWAY" cargo test --locked --features agentgateway-trial --test connector agentgateway::real_gateway_to_private_inventory -- --exact
```

Check the output for one passing test. This verifies the proxy and TLS hops. A site still needs current host, admission, projection and bypass proofs. Withdraw the route and drain workers before changing credentials. Rotate the signer and gateway trust independently and repeat the denial tests.
