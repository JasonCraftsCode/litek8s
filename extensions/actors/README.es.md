# litek8s-actors

[English](README.md) · [Especificación 17](../../docs/es/specs/17-actor-extensions.md) · [Registro de validación](../../docs/es/spec17-qualification.md) · [OpenAPI](contract/openapi.json)

Este paquete Rust 2024 tiene su propio espacio de trabajo, archivo de bloqueo de dependencias, migraciones, pruebas e imagen. Implementa el ensayo sintético de `shop-8`. El ensayo funciona sin modificar el binario de Kubernetes ni utilizar credenciales de un clúster existente. La ejecución en producción y el desarrollo real siguen pendientes de validación.

## Ejecutar un ensayo desechable

Desde la raíz del repositorio, usa Rust 1.99, un compilador nativo, Python con TLS 1.3 y OpenSSL. En Linux usa el destino musl y el compilador correspondientes.

```sh
dev/cargo build --locked --manifest-path extensions/actors/Cargo.toml
dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml
dev/cargo run --locked --manifest-path extensions/actors/Cargo.toml -- contract
dev/cargo run --locked --manifest-path extensions/actors/Cargo.toml -- rehearse
dev/cargo run --locked --manifest-path extensions/actors/Cargo.toml --example policy-shadow
extensions/actors/ci/check.sh
```

El último script también comprueba el formato, Clippy, el despliegue y el [proceso independiente de gestión](tests/site/management.py). Usa Cargo directamente para funcionar si se separa el repositorio. Configura `CARGO_BUILD_TARGET` y las variables del compilador para probar un destino concreto. El ensayo necesita un directorio temporal con permiso de escritura. La prueba crea archivos privados, usa solo la interfaz local y elimina sus propios procesos y datos.

- `contract` comprueba el manifiesto de casos y los resúmenes de los esquemas. `rehearse` ejecuta los 52 casos con cada motor nativo de políticas, los casos simulados de los harnesses y el piloto de desarrollo. La orden falla si falta un caso o cambia un resultado.
- `policy-shadow` compara decisiones y motivos entre los dos catálogos locales y comprueba una revisión de reversión. Consulta el [registro de políticas](policies/README.es.md) para configurar catálogos y comprobaciones externas con autenticación independiente.
- La [prueba de procesos](tests/site/management.py) inicia el coordinador con Cedar y un kubeconfig vacío. Registra a Mira y tres actores, envía la propuesta de Ana mediante MCP, rechaza la autoaprobación y acepta la decisión de Lee mediante la API. Interrumpe el proceso, rechaza una clave TLS equivocada, rota el certificado de Lee y comprueba que la cancelación persista tras otro reinicio.

## Iniciar un coordinador privado

Sigue la [guía de despliegue](deploy/README.es.md) para preparar configuraciones separadas de transporte y servicio. Esta configuración mínima sirve para gestión. Las rutas relativas se resuelven desde el archivo que las contiene.

```json
{"tenant":"shop-8","profile":"management","engine":"cel","tlsConfig":"tls.json","database":"journal.db"}
```

Ejecuta `litek8s-actors preflight --config site.json` y luego `litek8s-actors coordinator --config site.json`. La comprobación previa valida la configuración, las credenciales y la política seleccionada. Puede consultar las capacidades de un servicio de políticas configurado explícitamente. No crea el diario ni demuestra la eficacia de los controles del host. Compara el informe con la respuesta que recibe el operador de `GET /v1alpha1/integrations`. Esta también indica los propietarios y el estado de bloqueo.

1. Fija certificados distintos para el operador, el propietario, el solicitante y el revisor en el dominio de confianza de los actores. Usa `user/mira`, `user/ana` y `user/lee` para los tres roles humanos. Asigna `verifiedAt` únicamente tras una verificación independiente. Las decisiones sensibles requieren una antigüedad inferior a cinco minutos. El operador emite una invitación de un solo uso y el propietario la acepta por otra conexión. La invitación por sí sola no concede permisos de negocio.
2. El operador propone un propietario para `agent/support`, `service/stock` y `service/inventory`. Esa persona acepta cada revisión. Sigue la [secuencia de API y MCP](tests/transport.rs). MCP acepta solo los orígenes configurados y ofrece `access_preview`, `operation_propose`, `request_get` y `operation_get` según el rol. Usa la API HTTPS para las decisiones humanas.
3. Reutiliza la misma clave de propuesta en los reintentos. Revisa el resumen y la revisión exactos, el destino, los orígenes, el pagador, el coste máximo y las reservas acumuladas. Corregir una solicitud o patrocinar una excepción cambia el resumen. Pat puede patrocinar la excepción del almacén Este pero no aprobarla también. La aprobación en gestión nunca inicia un Job ni envía una solicitud al proveedor.
4. Habilita la ejecución de confianza por separado. El ejecutor, el conector, el inventario sintético, el trabajador y el adaptador opcional de firma usan distintas identidades. Solo el ejecutor tiene credenciales de la API de Kubernetes. Mantén deshabilitados los envíos hasta validar la gestión independiente de Pods y los controles del host y de la pasarela. Las bibliotecas de concesiones del clúster impiden que los actores se registren a sí mismos.
5. Una escritura incierta conserva sus reservas. Concíliala mediante la ruta de cierre del conector con autenticación separada y el identificador original de la operación. La ausencia en una consulta nunca libera fondos. Consulta el recibo y los saldos por dimensión de la operación y sigue el cursor de auditoría. La [recuperación](src/store/recovery.rs) incluye pruebas firmadas, aislamiento de escritores y restauraciones con bloqueo.

## Empaquetado

El [flujo de CI](../../.github/workflows/actors.yml) prueba el paquete independiente. Las compilaciones manuales y las etiquetas de versión coincidentes empaquetan binarios estáticos de Linux, sumas de verificación e imágenes basadas en scratch. El [Dockerfile](Dockerfile) espera `dist/litek8s-actors-linux-amd64` o `dist/litek8s-actors-linux-arm64`. La compilación local no publica versiones. Un Job de confianza usa una imagen fijada aparte con su tarea sintética inmutable y la CA pública de la pasarela.
