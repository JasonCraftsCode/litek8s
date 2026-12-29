# Ensayo de sitio de Spec 17

[English](README.md) · [Diseño](../../../docs/es/specs/17-actor-extensions.md) · [Criterios de validación](../../../docs/es/specs/17a-actor-implementation.md)

En este ensayo aislado para Linux, el [servidor nativo del sitio](../site-server/README.es.md) aloja el verificador y reenvía el tráfico a un Pod independiente de Agentgateway. El Pod del coordinador reúne la aprobación, la validación de solicitudes, la conciliación de Jobs y los envíos al proveedor. El inventario es la aplicación de prueba. Los trabajadores se ejecutan en Jobs temporales. Empieza solo con gestión. El generador no contacta con el clúster ni crea credenciales. Un plan generado no acredita la seguridad del sitio.

## Preparar y revisar la gestión

Usa Python 3.9 o posterior desde `extensions/actors`. Copia [site.example.json](site.example.json) fuera del repositorio. Sustituye los identificadores de ejemplo por los de imágenes aprobadas. Selecciona en `encryptedStorageClass` una clase con cifrado, retención y copias de seguridad verificados. El nombre de la clase y el PVC por sí solos no demuestran estas propiedades. El catálogo sintético solo admite `shop-8`. La gestión requiere únicamente `tenant`, `image` y `encryptedStorageClass`.

```sh
python3 -m unittest discover -s tests/site -v
python3 deploy/render.py management "$SITE" > "$TRIAL/management.json"
```

Revisa la lista de Kubernetes generada. Incluye un coordinador, un Service ClusterIP, una actualización Recreate, un PVC y ninguna credencial del clúster. La política de salida del coordinador impide iniciar conexiones. Concede acceso privado a clientes solo desde espacios de nombres con la etiqueta `actors.litek8s.dev/client=true`. Verifica la aplicación de las reglas tras la admisión. La comprobación TCP por sí sola no acredita el estado de mTLS o del diario.

Usa un kubeconfig desechable. Comprueba por separado el contexto y el UID de `kube-system`. Aplica solo los objetos revisados al entorno de ensayo. El operador crea cada espacio de nombres dedicado y prepara los Secrets referenciados antes de iniciar los Deployments. Nunca copies a un Job el kubeconfig del operador, las claves de firma del host o de la pasarela ni las credenciales de proveedores. Instalar el sistema no concede derechos de actor.

### Distribución de credenciales

El coordinador y el inventario usan cada uno un Secret `actors-<role>-tls` propio montado en `/etc/actors/tls`. Incluye `server.json`, `server.pem`, `server-key.pem` y `client-ca.pem` en cada uno. Usa los nombres DNS del Service como SAN del certificado y raíces de confianza distintas de las de Kubernetes. Sustituye las huellas del ejemplo por los resúmenes SHA-256 de los certificados finales en formato DER. Verifica a las personas de forma independiente y limita los orígenes al sitio.

```json
{
  "purpose": "management", "listen": "0.0.0.0:8443",
  "serverCert": "server.pem", "serverKey": "server-key.pem", "clientCa": "client-ca.pem",
  "allowedHosts": ["actors.actors-system.svc:8443"],
  "allowedOrigins": ["https://client.example"],
  "enrollmentDb": "/var/lib/actors/enrollment.db",
  "identities": [
    {"tenant": "shop-8", "sha256": "<operator-pin>", "subject": "operator/install", "role": "operator"},
    {"tenant": "shop-8", "sha256": "<owner-pin>", "subject": "user/mira", "role": "owner"}
  ]
}
```

Fija por separado las identidades de solicitantes, revisores y responsables de recuperación. Registra `verifiedAt` en segundos Unix solo tras una comprobación humana reciente. Acepta la invitación desde una sesión del propietario autenticada por separado. Verifica tanto la API como MCP antes de añadir credenciales de ejecución.

## Añadir el ensayo HTTP de confianza

1. Fija la [imagen de Agentgateway](../gateway/README.es.md) en `gatewayImage` y la imagen del trabajador en `placement.image`. Elige el nodo, la IP y el puerto del puente. Revisa por separado los planes inicial y del puente.

```sh
python3 -IB deploy/render.py bootstrap "$SITE" > "$TRIAL/jobs.json"
python3 -IB deploy/render.py bridge "$SITE" > "$TRIAL/bridge-plan.json"
```

2. Reserva `actors-jobs` exclusivamente para este ensayo. Mantén fuera los Secrets y las cuentas privilegiadas. Tras crearlo, asigna su UID a `placement.namespaceUid` y el UID de `kube-system` a `placement.clusterUid`. Usa solo el objeto `startupConfig` revisado como [configuración de salida del servidor nativo](../site-server/README.es.md). Incluye la dirección de escucha del puente, `agentGatewayRoute`, `"agentGatewayService":"agentgateway.actors-system.svc:9443"` y `routes` vacío. Cambiar la ruta requiere reiniciar el servidor. Asigna ese objeto exacto a `existingBridge` después de comprobarlo en el host. Nunca sobrescribas una ruta ajena.
3. Instala el inventario en `actors-inventory` con su propio diario. En `actors-inventory-tls` usa el propósito `inventory`, el host `inventory.actors-inventory.svc:8443` y `allowedOrigins` vacío. Omite `enrollmentDb`. Fija certificados independientes para `service/connector` y `service/reconciliation` con rol `connector`. Ambos clientes se ejecutan ahora en el coordinador.
4. Prepara el [verificador](verifier.es.md) e instala la lista del operador revisada antes de habilitar la ejecución. El webhook independiente limita el contenido de los Jobs. RBAC por sí solo no puede hacerlo. Mantén las credenciales del host, la clave de firma y el socket de control fuera de los Pods.
5. Prepara los Secrets de ejecución indicados a continuación y el [Secret de Agentgateway](../gateway/README.es.md). Revisa ambas listas antes de instalarlas.

```sh
python3 -IB deploy/render.py inventory "$SITE" > "$TRIAL/inventory.json"
python3 -IB deploy/render.py trusted-http "$SITE" > "$TRIAL/execution.json"
```

### Credenciales y acceso del coordinador

Conserva la inscripción activa del operador y del propietario. En `actors-coordinator-tls/server.json` añade `"internalListen":"0.0.0.0:9443"` e incluye `actors-internal.actors-system.svc:9443` en `allowedHosts`. Incluye el nombre DNS del Service en el certificado del servidor. Fija `service/verifier` con rol `verifier` y `service/recovery` con rol `recovery`. Retira de este archivo todos los certificados de los roles `runner`, `connector` y `gateway`. El [servicio de entrada de la pasarela](#entrega-en-la-pasarela) tiene sus propias credenciales.

Añade estos archivos a `actors-coordinator-tls`.

- `cluster-jwks.json` contiene las claves públicas de Kubernetes inscritas. Proporciona `verifier-jwks.json` para las pruebas independientes del sitio. Elimina `gateway-key.pem` y `gateway-jwks.json` de este Secret y regenera la configuración sin `gatewayKeys`, `signingKey` ni `keyId`.
- Solo con `executionMcp: true`, proporciona una clave P-256 PKCS#8 independiente en `mcp-continuation.pem`. El generador configura `continuationKey` y `continuationKeyId` para firmar el estado de la solicitud MCP devuelto al cliente. Finaliza las continuaciones pendientes antes de rotar la clave.
- `inventory-client.pem` y `reconciliation-client.pem` contienen cada uno una cadena de cliente y su clave privada independientes. Proporciona `inventory-ca.pem` y `reconciliation-ca.pem` para el mismo origen de inventario.
- `bridge.json` y sus tres archivos TLS autorizan solicitudes de Agentgateway. Nunca copies estos archivos del servidor al Pod de la pasarela.

Los dos Pods usan ServiceAccounts distintas, sistemas de archivos raíz de solo lectura y políticas de red separadas. Solo el coordinador de ejecución recibe un token proyectado de diez minutos para la API de Kubernetes como `litek8s-actors-runner`. Su política de salida permite DNS, inventario y la API integrada en `10.43.0.1:443` y en la IP del puente por el puerto 6443. Confirma esas direcciones y la aplicación efectiva de la política. Un ataque que controle el coordinador podría acceder al diario, la clave opcional de continuación MCP y los permisos de inventario y de Jobs. Las comprobaciones de los módulos no aíslan las credenciales dentro del proceso.

Para una operación incierta, autentícate como `service/recovery` en la ruta de gestión y envía `POST /v1alpha1/operations/{id}/close` solo con la `revision` actual. Comprueba el comprobante y las reservas pendientes. El trabajador y la pasarela no pueden usar esta ruta.

### Migrar desde procesos separados

Bloquea nuevas tareas, drena los Jobs, concilia las operaciones pendientes y guarda copias actuales de los diarios, las inscripciones y las claves. Detén el escritor anterior, el ejecutor, el conector, el puente de firma, la pasarela del host y el verificador independiente. Comprueba que el antiguo ejecutor ya no usa la ServiceAccount antes de reasignarla. Tras verificar la propiedad, elimina los Deployments, Services, políticas y Secrets dedicados que queden obsoletos. Aplicar la nueva lista por sí solo deja en pie los objetos antiguos.

Rota las identidades de servicio, actualiza la política y las huellas del inventario, instala el servidor nativo con la nueva configuración del puente e inscribe su verificador. Inicia un solo coordinador con el diario ya drenado y un Pod de pasarela. Comprueba el rechazo de credenciales retiradas, la ruta de la pasarela, el DNS, los accesos directos y un Job revisado hasta su limpieza antes de reabrir el acceso. Para revertir, drena de nuevo y restaura una configuración compatible con el estado actual protegido. Nunca ejecutes ambos escritores ni restaures un diario antiguo sobre un sistema activo.

### Imagen de demostración de confianza

Usa la imagen de actores fijada como argumento de compilación `BASE` con el fragmento de Dockerfile siguiente. Conserva su punto de entrada. Empaqueta el archivo sintético `worker.json` y el conjunto de CA públicas `gateway-ca.pem`. El certificado de la pasarela requiere la IP del puente entre sus SAN. Configura `placement.image` con el identificador de la imagen derivada y apruébala en el espacio de nombres dedicado. El ejecutor solo proporciona a `worker` los argumentos fijos de intento, plazo y puente. Drena las asignaciones anteriores antes de cambiar la plantilla o la imagen.

```json
{
  "bridge": "10.42.0.1:9443",
  "proposal": {
    "requestKey": "west-demo-1",
    "action": "inventory.reserve@1",
    "target": {"order": "R-17", "revision": 6, "warehouse": "West"},
    "arguments": {"sku": "SKU-42", "quantity": 3},
    "purpose": {"id": "fulfil-R-17", "revision": 1}
  }
}
```

```dockerfile
ARG BASE
FROM ${BASE}
COPY --chmod=0444 worker.json gateway-ca.pem /etc/actors/
```

Solicita `POST /v1alpha1/runs` con una clave de inicio `requestKey` única, `actor` igual a `agent/support`, `actorVersion` 1, `profile` igual a `trusted`, un `deadline` Unix dentro de una hora y la `proposal` anterior exacta. El coordinador compara la propuesta real con la entrada de inicio revisada. El proceso usa solo el token proyectado mediante TLS 1.3. Consulta la disponibilidad y la propuesta por clave cada segundo, hasta 300 rondas dentro del plazo. Una segunda revisión independiente autoriza la reserva. El proceso envía una sola continuación y se detiene si desconoce el resultado. Concilia mediante el diario. Para un ensayo independiente de lectura, usa `inventory.lookup@1` y otra clave en la imagen y el inicio. Cada imagen fija una entrada sintética. Reutilizar la clave entre intentos provoca un rechazo.

### Traspaso por el administrador

Este perfil usa **acceso mediado a Pods**. La cuenta `actors-system/litek8s-actors-runner` del coordinador necesita permisos sobre Jobs y ServiceAccounts, la lectura de dos UID de espacios de nombres y la comprobación autenticada de sus propios permisos. Retira las concesiones más amplias antes de iniciarlo. No concedas acceso directo a Pods, almacenamiento de Helm ni edición de RBAC. Omite el enlace directo para Pods del [ejemplo de RBAC](../../../docs/specs/17-runner-rbac.yaml).

Inscribe el [verificador del sitio](verifier.es.md) en el servidor nativo. Aloja el [registro de Pods](../src/pods/mod.rs), valida la admisión y publica pruebas firmadas con sus propias credenciales. Exige la [prueba de gestión](../src/runner/management.rs) del intento concreto con una vigencia máxima de diez segundos. Usa `podUid` nulo en el sujeto y la identidad completa de la cuenta en `runner`. Verifica la autoridad exclusiva sobre el controlador, la denegación del acceso directo, las pruebas negativas, la revisión y la aceptación del propietario. El array `pods` contiene como máximo un Pod efectivo verificado con su recibo. Usa un array vacío solo si el observador independiente acredita la ausencia. Autoriza la limpieza por separado. Nunca deduzcas estos controles de las etiquetas ni del Job enviado.

Al reducir o retirar permisos, deja de publicar la concesión anterior, bloquea las ediciones en cola y las acciones indirectas del controlador en el clúster, cierra los flujos e invalida la caché. Mantén el Pod en funcionamiento. Un archivo de corta vigencia por sí solo no garantiza la retirada inmediata. Confirma el traspaso solo tras conciliar las operaciones emitidas y descartar otras rutas de acceso mediante RBAC y controladores. El [adaptador de Helm](helm/README.es.md) requiere su propio administrador, credenciales y base de datos. Incluye el servidor nativo y cualquier adaptador de Helm independiente en los costes del sitio.

### Pruebas del host y de la pasarela

El generador del operador inicializa el ConfigMap `actors-host-evidence` en `actors-system` con un objeto `proofs.json` indexado por intento y después por `management`, `activate`, `running` o `destroyed`. Cada valor es un JWT ES256 compacto del verificador independiente del sitio. Usa conjuntos JWKS separados por dominio de confianza. La ausencia o caducidad de las pruebas impide la activación o renovación. Un retraso al propagar el ConfigMap puede impedir el uso de este perfil. No amplíes la vigencia para compensarlo.

La [comprobación del ejecutor](../src/runner/client.rs) exige el emisor `litek8s.dev/site-verifier`, la audiencia única `litek8s.dev/actors/runner`, `iat`, `nbf`, `exp` con un máximo de 30 segundos de vigencia, el `check` exacto y un `subject` con tenant, placement, attempt, generation, templateDigest, jobUid, accountUid y podUid. Usa null para un Pod aún sin vincular. La activación y renovación requieren el entorno `bundled-ipv4-crun` y las comprobaciones `rbac`, `singleServer`, `workerGuard`, `imageTrusted`, `bridgeTls`, `dnsRestricted`, `noAlternateRoute`, `gatewayBinding` y `workloadIsolated`. La destrucción exige `stopped` y `workspaceRemoved`. Nunca deduzcas estas afirmaciones de una carga o un manifiesto de entrada.

### Entrega en la pasarela

En `actors-coordinator-tls` incluye este `bridge.json` y los archivos indicados. Emite el certificado del servidor para `actors-gateway.actors-system.svc`. Agentgateway 1.8.1 se conecta al puerto 19444 y envía solo el nombre DNS del Service en la cabecera HTTP `Host`. Fija el SHA-256 del certificado de cliente de la pasarela en formato DER. Este servicio usa su propia raíz de confianza para clientes y carece de base de datos de inscripciones.

```json
{
  "purpose": "bridge", "listen": "0.0.0.0:19444",
  "serverCert": "bridge-server.pem", "serverKey": "bridge-server-key.pem",
  "clientCa": "bridge-client-ca.pem",
  "allowedHosts": ["actors-gateway.actors-system.svc"],
  "allowedOrigins": [],
  "identities": [
    {"tenant": "shop-8", "sha256": "<agentgateway-pin>", "subject": "service/agentgateway", "role": "gateway"}
  ]
}
```

El [reenvío nativo](../../../src/kube/egress/gateway/relay.rs) dirige el flujo TLS del trabajador a un Pod local listo de Agentgateway. Agentgateway valida la proyección, sustituye las cabeceras de identidad no fiables y reenvía el token y el JSON por mTLS. Comprueba la disponibilidad mediante `POST /v1alpha1/operations` y `{"attempt":"a-..."}`. Hasta que el coordinador vincule un Pod verificado, la respuesta puede ser 503. Reintenta solo esa lectura dentro del plazo. Para el inventario añade `proposal` y después `operationId` en el nivel superior. Nunca reintentes el envío automáticamente.

La [ejecución combinada](../src/coordinator/resident.rs) comprueba el token proyectado y la asignación vigente. Un valor privado de Rust vincula el método, la ruta, la dirección y el cuerpo canónico a esa asignación. El vínculo caduca en diez segundos como máximo y nunca después del token o la asignación. El diario comprueba los permisos vigentes y consume un nonce único en la transacción de adjudicación. El inventario nunca recibe el token del Job. Un token copiado puede reutilizarse mientras el Pod de confianza siga activo. El ensayo no valida cargas vinculadas al remitente ni cargas no fiables.

## Comprobar y revertir

Ejecuta las comprobaciones de acceso desde un cliente con conectividad privada. El directorio de certificados contiene `server-ca.pem` y los PEM combinados independientes `operator.pem`, `requester.pem` y `unassigned.pem`. El último enlaza con la CA de actores y carece de permiso para la bandeja de entrada. La prueba requiere kubectl, acceso de lectura y suplantación para verificar los permisos del ejecutor. Nunca lee Secrets.

Para medir memoria o rendimiento, genera el manifiesto en el equipo de compilación antes de instalar los binarios. Desde la raíz del repositorio, usa un directorio privado existente en `$TRIAL` y ejecuta los siguientes comandos.

En el equipo Linux de compilación, instala `llvm-tools-preview` de Rust y descomprime el perfil verificado de litek8s para la arquitectura. Las dos compilaciones de lanzamiento usan el mismo perfil mediante `dev/cargo`. Conserva la variable exportada en la misma sesión.

```sh
target=$(dev/cargo --print-target) &&
profile="$target.profdata" &&
gzip -dc "pgo/$profile.gz" > "$TRIAL/$profile" &&
(cd "$TRIAL" && sha256sum --check -) < "pgo/$profile.sha256" &&
export LITEK8S_PGO_PROFILE="$(cd "$TRIAL" && pwd)/$profile" &&
dev/cargo build --release --locked --manifest-path extensions/actors/Cargo.toml --bins \
  --message-format=json > "$TRIAL/actor-messages.jsonl" &&
dev/cargo build --release --locked --manifest-path extensions/actors/site-server/Cargo.toml \
  --bin litek8s --target-dir target/actor-site --message-format=json > "$TRIAL/server-messages.jsonl" &&
python3 -IB extensions/actors/tests/site/builds.py --site-server "$TRIAL/server-messages.jsonl" \
  < "$TRIAL/actor-messages.jsonl" > "$TRIAL/builds.json"
```

<a id="actor-pgo"></a>

**PGO opcional para actores**

En Linux x86_64, el [perfil opcional de actores](../../../bench/results/2026-12-28-spec17-actor-pgo/README.es.md) cubre el coordinador, la aplicación de inventario y el trabajador. Para compararlo con el perfil del servidor, ejecuta `export LITEK8S_PGO_ORDER=off` antes de las compilaciones anteriores, usa un entorno sin opciones adicionales de Rust y guarda el manifiesto y los binarios de referencia por separado. Desde la raíz del repositorio, recompila solo `litek8s-actors` con el perfil de actores y actualiza el manifiesto con estos comandos. Conserva el mismo servidor, shim y Agentgateway. Vuelve a crear las imágenes y actualiza los resúmenes fijados antes de desplegarlas.

```sh
(
  set -eu
  test "$(dev/cargo --print-target)" = x86_64-unknown-linux-musl
  profile=litek8s-actors-x86_64-unknown-linux-musl.profdata
  gzip -dc "pgo/$profile.gz" > "$TRIAL/$profile"
  (cd "$TRIAL" && sha256sum --check -) < "pgo/$profile.sha256"
  LITEK8S_PGO_PROFILE="$(cd "$TRIAL" && pwd)/$profile" LITEK8S_PGO_ORDER=off \
    dev/cargo build --release --locked --manifest-path extensions/actors/Cargo.toml \
      --bin litek8s-actors --message-format=json > "$TRIAL/actor-messages.jsonl"
  python3 -IB extensions/actors/tests/site/builds.py --site-server "$TRIAL/server-messages.jsonl" \
    < "$TRIAL/actor-messages.jsonl" > "$TRIAL/builds.json"
)
```

Guarda el manifiesto con los artefactos verificados y cópialo al entorno Linux de prueba. Ambos perfiles de lanzamiento usan `opt-level = "s"` y `codegen-units = 1`. El generador exige la optimización de tamaño y rechaza las aserciones de depuración. El muestreador verifica el resumen de cada `/proc/PID/exe` antes y después de la medición, incluida la suma fijada de Agentgateway 1.8.1 para la arquitectura. Sin compilaciones optimizadas verificadas, realiza solo comprobaciones funcionales. Ejecuta los siguientes comandos desde `extensions/actors`.

```sh
python3 tests/site/live.py trusted-http --site "$SITE" --url "$ACTOR_URL" \
  --operator-certs "$CERTS" --kubeconfig "$FIXTURE_CONFIG" --context "$FIXTURE_CONTEXT" \
  --cluster-uid "$CLUSTER_UID"
python3 tests/site/cost.py trusted-http coordinator="$C" gateway="$G" inventory="$I" litek8s="$S" \
  --builds "$TRIAL/builds.json" > "$TRIAL/idle.json"
```

Usa `live.py management` antes de habilitar la ejecución. La comprobación `trusted-http` también exige `inProcessExecution` en el informe de integraciones. Para `cost.py` usa cuatro PID del host distintos para el coordinador, la pasarela, el inventario y el servidor nativo. Para gestión sola usa `management coordinator="$C"`. Incluye los procesos adicionales con sus pruebas de compilación verificadas, por ejemplo `--extra notify="$M"`.

La ventana predeterminada de cinco minutos toma muestras cada segundo. Compara las medianas de las sumas simultáneas de PSS para los dos Pods, para ambos con el servidor nativo (`withServerMedianPssKiB`) y para el sitio completo con inventario. Incluye el servidor al comparar con la configuración anterior para contabilizar el verificador integrado. Incluye el uso de CPU de las sondas finalizadas. Comprueba la memoria del host y contabiliza los Jobs y monitores de ejecución por separado. Registra una referencia equivalente. Una sola medición no valida el sitio.

Antes de sustituir o retirar componentes, bloquea las nuevas autorizaciones, revoca las concesiones temporales, drena los Jobs, concilia las operaciones inciertas, exporta pruebas y guarda copias de las bases de datos y claves bajo custodia separada. Conserva las restricciones del host hasta confirmar la destrucción. Mantén bloqueado el sitio si faltan pruebas. Revoca las credenciales de servicio y los enlaces RBAC dedicados. Conserva los PVC cifrados según la política de retención. Elimina solo recursos dedicados y conserva el puente compartido preexistente. Confirma DNS, la aplicación ajena y el funcionamiento normal del clúster antes de declarar finalizada la retirada.

## Comparar niveles de integración SaaS

Desde `extensions/actors`, ejecuta `python3 -IB tests/site/saas.py "$BINARY"` con la ruta absoluta del binario de actores compilado, OpenSSL y Python con TLS 1.3. La prueba usa servicios locales privados, certificados desechables y bases de datos nuevas. Compara un servidor HTTP sin modificar tras una entrada autenticada con el proceso nativo de inventario. La primera aplicación expone una ruta directa accesible de forma deliberada. El informe registra solo pruebas del acceso y rechaza clasificar la ruta como protegida. La prueba de inventario rechaza escrituras directas de actores, inquilinos incorrectos y revisiones obsoletas. Confirma deduplicación, cierre, cargo final, historial de recuperación y reinicio. Ningún resultado acredita el control de salida de un Deployment de larga duración. Exige una identidad de carga verificada por separado, rutas privadas obligatorias y revocación antes de afirmar esa protección.

## Ensayar la habilitación y la reversión en privado

Desde `extensions/actors`, ejecuta `python3 -IB tests/site/lifecycle.py "$BINARY"` con OpenSSL y Python enlazado con TLS 1.3. Para medir el arranque, añade `--builds "$TRIAL/builds.json"` y, si cambia el binario, `--candidate-builds "$TRIAL/candidate-builds.json"`. Usa `--candidate "$CANDIDATE"` para probar otra compilación compatible. De forma predeterminada se prueba un cambio de configuración con el mismo binario. La prueba solo utiliza credenciales temporales, diarios SQLite, un kubeconfig vacío y conexiones locales.

El ensayo registra los actores en gestión, rechaza el arranque si se comparten claves de firma o faltan pruebas y después habilita el servicio interno HTTP de confianza. Comprueba la separación de roles y el rechazo de peticiones sin firma. Cancela un lanzamiento revisado antes de activar el Job, interrumpe el drenado, comprueba el rechazo de una reversión prematura, reinicia el perfil de ejecución y simula únicamente la confirmación del ejecutor de que no hay recursos. Verifica que no quedan operaciones abiertas antes de revertir. Los certificados de servicio anteriores deben perder acceso y el puerto interno debe cerrarse. La decisión y el historial deben conservarse al revertir y restaurar una copia actualizada tras el drenado. La retirada verifica el cierre de puertos y la eliminación de la instalación temporal. Se prueba un servicio local independiente en ocho etapas. El informe indica los requisitos de disponibilidad y clúster sin medir. Nunca uses este procedimiento para restaurar una copia antigua sobre un diario activo. El ensayo local simula las interfaces de servicio anteriores para inyectar fallos. Solo la configuración combinada de ejecución permite abrir los puertos del despliegue.

## Medir el perfil de gestión local en Linux

Ejecuta `python3 -IB tests/site/matrix.py "$BINARY" --builds "$TRIAL/builds.json" --output "$TRIAL/new-management-results"` en cada arquitectura Linux aislada, con un binario de publicación y acceso de lectura a `/proc/*/smaps_rollup`. El directorio debe ser nuevo. Reserva unos 46 minutos. Tres ensayos independientes miden el inicio del proceso hasta la primera respuesta autenticada, cinco minutos en reposo, 1, 5 y 20 tareas simultáneas de propuesta y lectura, cinco minutos tras la cancelación y cinco minutos de contadores del host después de retirar el proceso. Cada ensayo verifica que no haya envíos ni recibos. El servicio admite 16 peticiones normales simultáneas, por lo que el informe incluye cada rechazo explícito `429 busy` previo a la admisión y el tiempo de reintento de la misma petición. Los errores de transporte y resultados inciertos hacen fallar la prueba.

Cada archivo de ensayo contiene las muestras sincronizadas originales. Solo se genera `summary.json` si se completa toda la matriz en condiciones comparables. Las mediciones del host incluyen el cliente de prueba y el muestreador. El ensayo excluye el coste de la imagen de contenedor, las operaciones del clúster, el envío protegido y los complementos. El binario arranca con estado nuevo de la aplicación sin vaciar las cachés del sistema operativo. Conserva mediciones independientes de los perfiles instalados y de la pasarela.

## Ejecución supervisada opcional

La instalación por defecto no incluye un supervisor. Para el [ensayo de supervisión](../policies/OVERSIGHT.es.md), añade un objeto `oversight` en la raíz del archivo del sitio antes de generar el coordinador. Registra la [clave pública del testigo](../AUDIT.es.md), al propietario, a un revisor y certificados mTLS independientes para `service/auditor` y `service/watch` con sus respectivos roles. Sustituye los valores de ejemplo. La lista del operador fija el máximo de permisos. Se sigue exigiendo una asignación revisada.

```json
{"auditKey":"<64 hex digits>","owner":"user/mira","permissions":["report","notify","pause","cancel"]}
```

Genera e inspecciona el plan habitual `trusted-http`. El servicio queda registrado con la huella de la imagen fijada en el sitio. Tras la aprobación, configura `oversight.watch` con el siguiente objeto y la revisión, ejecución y generación reales.

```json
{"assignment":"<64 hex digits>","revision":1,"run":"support-41","generation":1,
 "cancelOnFinding":true,"maxPolls":120}
```

Ejecuta `python3 deploy/render.py supervisor site.json` desde este paquete. Inspecciona por separado el Job, la cuenta, los ajustes y la política. El único Secret que aporta el operador es `actors-supervise-tls` en `actors-system`, con `coordinator-ca.pem` y el archivo combinado `coordinator-client.pem` del supervisor. Excluye de este Secret todas las credenciales del servidor, el emisor de identidad, el publicador, el firmante y el host. El Job no tiene reintentos. Usa el puerto de gestión dentro de la red privada y solicita salida únicamente hacia el coordinador y el DNS del clúster. Verifica las etiquetas DNS, la aplicación efectiva de las políticas y la ausencia de rutas alternativas antes de usarlo. Las pruebas del generador inspeccionan manifiestos. La prueba de aceptación de contenedores usa un motor Docker aislado con observaciones simuladas y firmadas.

Revoca la asignación antes de quitar el Job y sus objetos privados. Revisa la bandeja independiente de incidentes, concilia los efectos pendientes y conserva el testigo. Reutilizar un nombre no concede acceso a un Pod de reemplazo.
