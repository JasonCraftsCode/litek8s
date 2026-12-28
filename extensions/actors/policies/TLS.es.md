# Exigir TLS híbrido en un salto privado de actores

[English](TLS.md) · [Credenciales del emisor](ISSUER.es.md) · [Pruebas de transporte](../tests/transport.rs)

Añade `"tlsProfile": "hybridOnly"` al archivo JSON de transporte indicado en `tlsConfig`. Aplícalo a cada punto de escucha que deba cumplir el requisito. Un coordinador utiliza el mismo perfil en sus interfaces de gestión e interna. Los servicios independientes de inventario, conector y puente tienen sus propios archivos. El perfil predeterminado `standard` admite los [grupos predeterminados de rustls con AWS-LC](https://docs.rs/rustls/latest/rustls/crypto/aws_lc_rs/static.DEFAULT_KX_GROUPS.html), incluidos los clásicos. Ambos perfiles requieren TLS 1.3 y certificados de cliente.

El perfil estricto solo conserva [X25519MLKEM768](https://docs.rs/rustls/latest/rustls/crypto/aws_lc_rs/kx_group/static.X25519MLKEM768.html). Si el grupo no está disponible, falla la comprobación previa. Si el otro extremo solo ofrece grupos clásicos, falla la negociación TLS. Si falta el grupo negociado o se desconoce, la conexión se cierra antes de HTTP. El enrutador integrado no controla la negociación y rechaza el perfil estricto.

Usa `api::hybrid_client_config(ca, cert, key)` para que un cliente Rust rechace también los servidores que solo admitan grupos clásicos. Indica la CA de actores, la cadena de certificados del cliente y la clave privada en archivos PEM. La función devuelve una configuración de cliente rustls limitada a ese grupo y a TLS 1.3. Quien realiza la llamada aún debe restringir el destino, los proxies, las redirecciones y los tiempos de espera. La [prueba de integración](../tests/transport.rs) muestra cómo usarla con reqwest. Los clientes ordinarios pueden conectarse si admiten el grupo. Una conexión correcta por sí sola no demuestra que el cliente rechace una degradación en otra ruta.

## Inspeccionar el salto

El informe de comprobación previa del coordinador incluye `transport.tlsVersion`, `transport.tlsProfile` y `transport.keyExchangeGroups`. Con el perfil estricto se esperan `"1.3"`, `"hybridOnly"` y `["X25519MLKEM768"]`. Estos campos describen la configuración. El servidor integrado también informa del grupo negociado en la cabecera de respuesta `x-actor-tls-group`. Compárala con la observación TLS local del cliente. Esta cabecera solo sirve para diagnóstico. Nunca la uses para autorizar ni para demostrar las propiedades de otro salto tras una terminación TLS.

```sh
dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --test transport hybrid_ -- --nocapture
```

Las pruebas en el bucle local comparan ambos extremos de una misma conexión autenticada, incluso si el cliente ofrece varios grupos y sitúa X25519 primero. Comprueban que el servidor estándar puede negociar X25519 y que los dos extremos estrictos rechazan a un interlocutor limitado a X25519. También ejercitan HTTP directo y MCP con identidades de actores separadas.

Este perfil cubre el establecimiento de claves en la conexión elegida. Valida por separado cada tramo de proxy, emisor externo, base de datos y cliente posterior. Las pruebas usan certificados clásicos desechables. Mantén inventarios separados de la verificación de firmas y la rotación de claves de certificados, tokens, artefactos, auditoría y copias de seguridad. La [prueba del emisor](../trials/identity/README.es.md) ejercita las firmas de tokens no admitidas por separado.
