# litek8s-actors

[English](README.md) · [Especificación 17](../../docs/es/specs/17-actor-extensions.md) · [Registro de validación](../../docs/es/spec17-qualification.md) · [OpenAPI](contract/openapi.json)

[Gobierno](policies/GOVERNANCE.es.md) · [Evidencia](AUDIT.es.md) · [Agentgateway](gateway/README.es.md) · [Piloto de desarrollo](PILOT.es.md) · [Notificaciones](NOTIFICATIONS.es.md)

[TLS](policies/TLS.es.md) · [Emisor](policies/ISSUER.es.md) · [Prueba de Rauthy](trials/identity/README.es.md) · [PostgreSQL](POSTGRES.es.md) · [Baja de un inquilino](policies/RETIREMENT.es.md)

Este paquete Rust 2024 tiene su propio espacio de trabajo, archivo de bloqueo de dependencias, migraciones, pruebas e imagen. Implementa el ensayo sintético de `shop-8`. El ensayo funciona sin modificar el binario de Kubernetes ni utilizar credenciales de un clúster existente. La ejecución en producción y el desarrollo real siguen pendientes de validación. El perfil `trusted-http` instalado añade dos Pods. [Agentgateway](gateway/README.es.md) autentica a los trabajadores. Un único coordinador concilia los Jobs, verifica la identidad de los trabajadores, comprueba las aprobaciones y llama al inventario. El [servidor nativo del sitio](site-server/README.es.md) aloja el verificador independiente. El inventario representa una aplicación separada. Cada trabajador se ejecuta en su propio Job temporal.

El [perfil de revisión](deploy/review.es.md) conecta Rig, Pi o [Goose gestionado](deploy/skills.es.md) a un modelo privado simulado. El trabajador puede leer archivos autorizados, proponer un cambio y solicitar una prueba. El [traspaso sin conexión](deploy/review-export.es.md) exige una aprobación independiente. Consulta la [cronología](deploy/review-timeline.es.md) y los [resultados](../../bench/results/2026-12-28-spec17-connected/README.es.md).

## Ejecutar un ensayo desechable

Desde la raíz del repositorio, usa Rust 1.99, un compilador nativo, Python con TLS 1.3 y OpenSSL. En Linux usa el destino musl y el compilador correspondientes. Estas pruebas comprueban el funcionamiento. Para todas las mediciones de memoria y rendimiento usa las [compilaciones optimizadas y los pasos de verificación](deploy/README.es.md).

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
- La [prueba de procesos](tests/site/management.py) inicia el coordinador con Cedar y un kubeconfig vacío. Registra a Mira y tres actores, envía la propuesta de Ana mediante MCP, rechaza la autoaprobación y acepta la decisión de Lee mediante la API. Interrumpe el proceso, rechaza una clave TLS equivocada, rota el certificado de Lee y comprueba que la cancelación persista tras otro reinicio. Ren acepta el traspaso planificado de Soporte después de ese reinicio. Mira conserva la propiedad de los demás servicios.

## Iniciar un coordinador privado

Sigue la [guía de despliegue](deploy/README.es.md) para preparar configuraciones separadas de transporte y servicio. Esta configuración mínima sirve para gestión. Las rutas relativas se resuelven desde el archivo que las contiene.

```json
{"tenant":"shop-8","profile":"management","engine":"cel","tlsConfig":"tls.json","database":"journal.db"}
```

Ejecuta `litek8s-actors preflight --config config.json` y luego `litek8s-actors coordinator --config config.json` con el archivo del coordinador anterior. El generador usa un plan del sitio independiente. La comprobación previa valida la configuración, las credenciales y la política seleccionada. Puede consultar las capacidades de un servicio de políticas configurado explícitamente. No crea el diario ni demuestra la eficacia de los controles del host. Compara el informe con la respuesta que recibe el operador de `GET /v1alpha1/integrations`. Esta también indica los propietarios y el estado de bloqueo.

1. Fija certificados distintos para el operador, el propietario, el solicitante y el revisor en el dominio de confianza de los actores. Usa `user/mira`, `user/ana` y `user/lee` para los tres roles humanos. Asigna `verifiedAt` únicamente tras una verificación independiente. Las decisiones sensibles requieren una antigüedad inferior a cinco minutos. El operador emite una invitación de un solo uso y el propietario la acepta por otra conexión. La invitación por sí sola no concede permisos de negocio.
2. El operador propone un propietario para `agent/support`, `service/stock` y `service/inventory`. Esa persona acepta cada revisión. Sigue la [secuencia de API y MCP](tests/transport.rs). MCP acepta solo los orígenes configurados y ofrece `access_preview`, `operation_propose`, `request_get` y `operation_get` según el rol. Usa la API HTTPS para las decisiones humanas.
3. Reutiliza la misma clave de propuesta en los reintentos. Revisa el resumen y la revisión exactos, el destino, los orígenes, el pagador, el coste máximo y las reservas acumuladas. Corregir una solicitud o patrocinar una excepción cambia el resumen. Pat puede patrocinar la excepción del almacén Este pero no aprobarla también. La aprobación en gestión nunca inicia un Job ni envía una solicitud al proveedor.
4. Activa la ejecución mediante el [despliegue combinado](deploy/README.es.md). El coordinador recibe la credencial limitada para Jobs y dos identidades de inventario. Sus módulos comparten memoria y diario. Un ataque que controle ese proceso obtiene esos permisos. Mantén las claves del verificador y la inspección del host fuera de ambos Pods. Comprueba la admisión y los controles de red antes de autorizar envíos.
5. Una escritura incierta conserva sus reservas. Autentícate como `service/recovery` en el servicio de gestión del coordinador y envía `POST /v1alpha1/operations/{id}/close` con el ID de la operación original y `{"revision":1}`, sustituyendo el valor por la revisión actual. Una búsqueda sin resultado nunca libera fondos. Consulta el comprobante, los saldos y el cursor de auditoría. Véase [recuperación](src/store/recovery.rs) para las pruebas firmadas, el bloqueo de escritores y las restauraciones bloqueadas.

## Asignar supervisión limitada

Consulta la [guía de supervisión](policies/OVERSIGHT.es.md) para registrar una persona, un servicio o un agente asesor, revisar la vista previa y obtener aprobación independiente. Solo el verificador envía señales clasificadas al extremo interno `POST /v1alpha1/events`. El supervisor lee sus eventos filtrados mediante `GET /v1alpha1/events`, cita un evento visible en `oversight.report@1` y necesita permiso independiente para cancelar la ejecución retenida. El propietario y el revisor pueden consultar `incidents` en `GET /v1alpha1/requests`. Un revisor independiente con autenticación reciente resuelve el episodio mediante `resolveOversight` tras comprobar las pruebas. Ni la [confirmación de guardia](NOTIFICATIONS.es.md) ni la revocación del supervisor liberan la retención.

## Exigir más de una persona revisora

Para un registro de organización, añade `"reviewQuorum":2` a la configuración del sitio **antes del primer inicio**. Registra identidades distintas de personas revisoras aptas en la configuración TLS. El umbral admitido es de 1 a 16, limitado por el número de personas disponibles. Si se omite, basta con una persona revisora independiente. El gobierno personal tiene sus propias reglas de confirmación. El coordinador rechaza los reinicios con un umbral distinto.

Cada persona revisora obtiene la solicitud vigente y envía una decisión por separado con la revisión y el resumen criptográfico exactos. Consulta `independentVotes` y `reviewQuorum` en la solicitud. Sigue pendiente hasta el último voto. Una segunda cuenta de la misma persona no suma otro voto. El coordinador vuelve a comprobar todos los votos antes de autorizar el envío. El [testigo independiente](AUDIT.es.md) comprueba los resúmenes, las identidades, el umbral y la caducidad registrados antes de firmar la retención. Solo el coordinador tiene acceso al directorio y a las políticas vigentes.

## Usar los protocolos privados

- La ruta de gestión es `POST /mcp`. Admite las versiones 2025-06-18 y 2025-11-25 y las [solicitudes sin sesión de 2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http). En esta última, usa `server/discover` y envía `MCP-Protocol-Version`, `MCP-Method` y el `MCP-Name` correspondiente para las llamadas con nombre. Acepta JSON y flujos de eventos. Incluye en cada `params._meta` la versión del protocolo, la información del cliente y sus capacidades. La [prueba de transporte](tests/transport.rs) construye las solicitudes exactas. Mantén desactivada la [ruta de herramientas](gateway/README.es.md) hasta que el sitio habilite explícitamente `executionMcp` para ambos Pods.
- Para habilitar la bandeja privada de revisión [A2A 1.0](https://a2a-protocol.org/v1.0.0/specification/), añade `"a2a":{"authority":"127.0.0.1:8443","requesters":["user/ana"]}` a la configuración TLS de gestión. Indica un host permitido exacto y una identidad solicitante registrada. El perfil requiere certificados de cliente y es incompatible con el modo de emisor. Usa `GET /v1alpha1/a2a/card` y `POST /v1alpha1/a2a` con `A2A-Version: 1.0` en POST. La [prueba de gestión](tests/site/management.py) muestra `SendMessage`, `ListTasks` para solicitudes pendientes, `GetTask` y `CancelTask`. Usa la clave de propuesta como identificador del mensaje y conserva juntos los identificadores de tarea y contexto que recibas. Finalizar la revisión por sí solo no demuestra que se haya ejecutado la acción. Solo un recibo válido confirma el efecto. Se deshabilitan los mensajes arbitrarios, los flujos y los votos por A2A.

### Avisos opcionales de revisión por A2A

Con el perfil TLS de gestión estándar, el administrador puede añadir el siguiente `callback` dentro de `a2a`. El PEM de identidad contiene un certificado y una clave independientes para el notificador. El receptor debe verificar esa identidad de cliente. En la configuración del administrador usa un origen HTTPS canónico sin ruta.

```json
{"tenant":"shop-8","subject":"user/ana","destination":{"url":"https://127.0.0.1:9444","ca":"receiver-ca.pem","identity":"notifier.pem"}}
```

Comprueba `capabilities.pushNotifications` en la ficha privada del solicitante. Los [métodos JSON-RPC de A2A 1.0](https://a2a-protocol.org/v1.0.0/specification/) opcionales usan el mismo extremo autenticado. Este perfil limita los [campos de configuración](https://raw.githubusercontent.com/a2aproject/A2A/v1.0.0/specification/a2a.proto) a las siguientes combinaciones.

| Método | Ejemplo de `params` |
| --- | --- |
| `CreateTaskPushNotificationConfig` | `{"taskId":"review-41","url":"https://127.0.0.1:9444/v1alpha1/a2a/notifications"}` |
| `ListTaskPushNotificationConfigs` | `{"taskId":"review-41"}` |
| `GetTaskPushNotificationConfig` y `DeleteTaskPushNotificationConfig` | `{"taskId":"review-41","id":"<identificador de configuración devuelto>"}` |

Suscríbete mientras la revisión esté pendiente. La URL debe coincidir exactamente con el origen registrado y la ruta fija. El servicio permite una suscripción por tarea y hasta 32 para esta asignación. Rechaza los tokens del cliente y las redirecciones. La suscripción caduca con la operación. La [prueba de avisos](tests/site/callback.py) verifica el reinicio, la revocación y la actualización mínima de estado con `application/a2a+json`. Elimina duplicados con `statusUpdate.metadata.deliveryId` y consulta el estado actual mediante `GetTask`. Estos avisos son independientes de las [notificaciones de guardia](NOTIFICATIONS.es.md).

## Transferir Soporte y reservar capacidad para hijos

Usa `POST /v1alpha1/actors/support/changes` con la revisión `ownershipRevision` actual de las integraciones. Sigue la [prueba de procesos](tests/site/management.py) y los [formatos de solicitud](contract/openapi.json). La persona propietaria registrada propone a otra persona con un plazo máximo de 24 horas. Con `planned`, la aceptación por la persona propuesta confirma el traspaso. Con `confirmedDeparture`, la aceptación solo deja preparado el plan. Ambas personas pueden retirarlo antes del traspaso. Verifica por separado y de forma reciente la identidad de cada participante.

Para probar la baja confirmada, configura `departureKey` en el coordinador con la clave pública Ed25519 hexadecimal de un directorio independiente. El operador envía una declaración JSON canónica firmada hace menos de un minuto y vinculada al propietario, actor, inquilino y revisión de propiedad. La ausencia de la declaración o una firma inválida impiden el traspaso. Una baja verificada sin sucesor apto que haya aceptado previamente suspende el trabajo. Mantén la clave de firma fuera del coordinador y del trabajador.

Las reservas para hijos están deshabilitadas por defecto. Para reproducir [el ensayo](tests/site/management.py) con un diario de gestión nuevo, añade `"childRights":["child.create","child.allocate","child.retire"]` a la configuración del sitio. Fija credenciales distintas para el servicio `agent/support` y el verificador de recuperación. Configura también un revisor identificado. Estos derechos quedan fijados al crear el diario y no se pueden cambiar reiniciando con otra configuración. El [coordinador](src/coordinator/children.rs) enumera los demás derechos admitidos. Ninguno permite al hijo ejecutar tareas ni acceder a proveedores.

Usa la misma ruta de cambios de Soporte. El propietario actual envía `acceptChildTemplate` con la revisión de propiedad y la plantilla completa. Un revisor usa `inspectChildTemplate`, comprueba las condiciones y el pagador y envía `reviewChildTemplate` con la revisión y el resumen exactos de la plantilla. El padre autenticado envía `childCommand` con esa revisión y una clave de solicitud nueva por cambio. Reutiliza la clave en los reintentos. El [diario](src/store/children.rs) limita a todos los descendientes, incluidos los sustitutos. Solo la identidad de recuperación puede enviar `settleChild` tras la retirada o caducidad con un informe final de uso verificado. Los cargos inciertos conservan la reserva.

La migración a la versión 2 del diario conserva las reservas anteriores. Haz una copia de seguridad antes de abrir el diario con esta compilación. Los binarios anteriores rechazan la versión 2. Nunca restablezcas la versión ni abras una copia antigua para escritura sin [aislar los escritores y conciliar las operaciones](src/store/recovery.rs).

## Empaquetado

El [flujo de CI](../../.github/workflows/actors.yml) prueba el paquete independiente. Las compilaciones manuales y las etiquetas de versión coincidentes empaquetan binarios estáticos de Linux, sumas de verificación e imágenes basadas en scratch. El [Dockerfile](Dockerfile) espera `dist/litek8s-actors-linux-amd64` o `dist/litek8s-actors-linux-arm64`. La compilación local no publica versiones. Un Job de confianza usa una imagen fijada aparte con su tarea sintética inmutable y la CA pública de la pasarela. Compila por separado el [servidor nativo del sitio](site-server/README.es.md) y fija la imagen verificada de Agentgateway en `gatewayImage`. Para las mediciones usa solo artefactos de lanzamiento optimizados con [pruebas de compilación](deploy/README.es.md).

Para una etiqueta de versión `actors-v`, el flujo firma la procedencia de ambos conjuntos de artefactos Linux cuando pasa la matriz de pruebas. Las compilaciones manuales y las copias locales no están firmadas. Descarga el artefacto completo de una arquitectura en un directorio vacío bajo control del operador. Obtén el repositorio, la etiqueta y el identificador completo de la revisión aprobada por un canal independiente. Usa una copia de confianza del [verificador de versiones](ci/verify_release.py) y una versión de GitHub CLI que admita atestaciones antes de cargar la imagen o ejecutar cualquier artefacto.

```sh
python3 -IB ci/verify_release.py "$STAGED_ARTIFACTS" --architecture arm64 \
  --repository "$TRUSTED_REPOSITORY" --tag "$APPROVED_TAG" --commit "$APPROVED_COMMIT"
```

Usa `amd64` para x86_64. Repite la verificación tras cambios de confianza, incluso para el contenido de la caché. Mantén el directorio privado e intacto hasta el uso. La comprobación cubre el archivo de imagen exportado. Una copia en un registro sigue necesitando la huella de imagen y el permiso de carga aprobados por el sitio. La publicación y el despliegue son decisiones independientes del operador.
