# Optional identity service measurements

[Español](README.es.md) · [Reproduction and methodology](../../../../extensions/actors/trials/identity/README.md#measure-the-optional-issuer-separately)

The [lifecycle transcript](lifecycle.txt) records the real, isolated Rauthy 0.38.5 trial. [Run metadata](metadata.json) identifies the input files, measured executables and environment. The [cost report](cost.json) contains individual latency samples, nearest-rank p95, CPU usage, process PSS and peak container memory. The `idp` measurements cover Rauthy and its embedded components. The `pg` measurements cover the independent PostgreSQL container. Neither belongs to the four-process actor service budget.

Each backend ran 20 successful requests per method, serially, after the functional tests for that phase. The password and passkey timings include browser automation and PKCE. The passkey used a virtual authenticator. The token indicated generic MFA and lacked the required assurance context. Approval remained blocked. Refresh and external fine-grained authorization are disabled in this profile. The issuer and database connections were not measured for hybrid key exchange. The private actor API and MCP required X25519MLKEM768.

The embedded startup includes initial provisioning. PostgreSQL service startup includes cluster initialization. The migration and both subsequent issuer restarts are recorded separately. All startup observations include polling delays. This run used local PostgreSQL. Managed PostgreSQL remains unqualified. Other work on the physical host could affect timing. These short samples do not establish capacity, a provider ranking or production readiness.
