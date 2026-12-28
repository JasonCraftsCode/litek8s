# Ensayo de sitio de Spec 17

[English](README.md) · [Diseño](../../../docs/es/specs/17-actor-extensions.md) · [Criterios de validación](../../../docs/es/specs/17a-actor-implementation.md)

Estos manifiestos sirven para un ensayo aislado en un solo servidor Linux. El sitio aún requiere validación en vivo. Empieza por la gestión. El perfil de ejecución necesita pruebas del host específicas del sitio y una pasarela que firme las solicitudes. El generador no contacta con ningún clúster, crea credenciales ni modifica rutas del host.

## Preparar y revisar la gestión

Usa Python 3.9 o posterior desde `extensions/actors`. Copia [site.example.json](site.example.json) fuera del repositorio. Sustituye los identificadores de ejemplo por los de imágenes aprobadas. Selecciona en `encryptedStorageClass` una clase con cifrado, retención y copias de seguridad verificados. El nombre de la clase y el PVC por sí solos no demuestran estas propiedades. El catálogo sintético solo admite `shop-8`. La gestión requiere únicamente `tenant`, `image` y `encryptedStorageClass`.

```sh
python3 -m unittest discover -s tests/site -v
python3 deploy/render.py management "$SITE" > "$TRIAL/management.json"
```

Revisa la lista de Kubernetes generada. Incluye un coordinador, un Service ClusterIP, una actualización Recreate, un PVC y ninguna credencial del clúster. La política de salida del coordinador impide iniciar conexiones. Concede acceso privado a clientes solo desde espacios de nombres con la etiqueta `actors.litek8s.dev/client=true`. Verifica la aplicación de las reglas tras la admisión. La comprobación TCP por sí sola no acredita el estado de mTLS o del diario.

Usa un kubeconfig desechable. Comprueba por separado el contexto y el UID de `kube-system`. Aplica solo los objetos revisados al entorno de ensayo. El operador crea cada espacio de nombres dedicado y prepara los Secrets referenciados antes de iniciar los Deployments. Nunca copies a un Job el kubeconfig del operador, las claves de firma del host o de la pasarela ni las credenciales de proveedores. Instalar el sistema no concede derechos de actor.

### Distribución de credenciales

Cada servicio usa su propio Secret `actors-<role>-tls` montado en `/etc/actors/tls`. Proporciona `server.json`, `server.pem`, `server-key.pem` y `client-ca.pem` para cada servidor. Los SAN de los certificados deben coincidir con los nombres de los Services. Usa raíces de confianza privadas independientes de Kubernetes. Este ejemplo de gestión requiere huellas SHA-256 reales de los certificados DER finales, personas verificadas por separado, credenciales para cada propósito y los orígenes exactos del sitio.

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

```sh
python3 deploy/render.py bootstrap "$SITE" > "$TRIAL/jobs.json"
python3 deploy/render.py bridge "$SITE"
python3 deploy/render.py inventory "$SITE" > "$TRIAL/inventory.json"
python3 deploy/render.py trusted-http "$SITE" > "$TRIAL/execution.json"
```

1. Revisa por separado la preparación inicial. Reserva `actors-jobs` exclusivamente para el ejecutor. Mantén fuera los secretos y las cuentas privilegiadas. Un Role no puede limitar el contenido del Job. Exige controles independientes de admisión si el ejecutor queda fuera del límite de confianza. Tras la creación, configura `placement.namespaceUid` y `placement.clusterUid` con los UID observados del espacio de nombres y de `kube-system`. Fija el nodo servidor, la imagen de confianza y el puente. La imagen incluye su punto de entrada y las raíces de confianza del puente. Solo se montan la proyección de corta duración y el espacio de trabajo temporal.
2. Compara el plan del puente con la configuración real del host. Añadir o cambiar `LITEK8S_EGRESS_CONFIG` requiere reiniciar el servidor bajo control del operador. Reutiliza una ruta compatible sin reiniciar. El generador rechaza los conflictos. Asigna a `existingBridge` la configuración `startupConfig` confirmada solo después de verificar el host. Usa [la configuración de Agentgateway de versión fija](../gateway/README.es.md) con TLS, límites de tráfico y la [interfaz de vinculación](../src/runner/gateway.rs). Una regla genérica de aceptación de JWT es insuficiente. Mantén los envíos deshabilitados hasta probar rutas alternativas, DNS, interrupciones, flujos existentes y vinculación del emisor.
3. Instala el inventario por separado en `actors-inventory` con su propio diario. Su servidor usa el propósito `inventory` y el host `inventory.actors-inventory.svc:8443`. Fija por separado `service/connector` y `service/reconciliation` con el rol `connector`. El servidor del conector usa el propósito `connector` y el host `connector.actors-system.svc:8443`. Fija `service/gateway` con el rol `gateway` y `service/recovery` con el rol `recovery`. Ambas configuraciones omiten `enrollmentDb` y dejan vacío `allowedOrigins`.
4. La lista de ejecución actualiza el coordinador. Añade `internalListen` con el valor `0.0.0.0:9443`, incluye `actors-internal.actors-system.svc:9443` en los hosts y el certificado, y registra huellas distintas para el ejecutor, el conector, la pasarela de disponibilidad y el cliente de recuperación con sus roles propios. Proporciona `gateway-jwks.json` al coordinador y al conector. El coordinador y el ejecutor necesitan `verifier-jwks.json`, independiente de las claves de la pasarela. El ejecutor también necesita `coordinator-ca.pem` y `coordinator-client.pem`. El conector requiere pares independientes `<name>-ca.pem` y `<name>-client.pem` para `coordinator`, `inventory`, `recovery` y `reconciliation`. Cada PEM de cliente combina una cadena de certificados y su clave privada. Reinicia una sola réplica, con las escrituras bloqueadas, para rotar las credenciales. Verifica que la clave anterior deje de funcionar.
5. Prepara la fuente independiente de pruebas del host que se describe a continuación. Solo el ejecutor recibe un token proyectado de la API de Kubernetes. Lee dos espacios de nombres concretos y gestiona Jobs y sus cuentas de servicio en `actors-jobs`. La pasarela permanece fuera de Kubernetes. Comprueba que el conector vea la IP de origen esperada del puente. Verifica por separado cada ruta directa alternativa de entrada y salida. Estas políticas no garantizan los controles del host.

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

El generador selecciona el **acceso mediado a Pods**. La cuenta `actors-system/litek8s-actors-runner` necesita permisos sobre Jobs y cuentas, la lectura de dos UID de espacios de nombres y la comprobación autenticada de sus propios permisos. No le concedas acceso directo a Pods, al almacenamiento de Helm ni a la edición de RBAC. No apliques el enlace directo de Pods del [ejemplo de RBAC](../../../docs/specs/17-runner-rbac.yaml) a este perfil. Retira los enlaces anteriores más amplios antes de habilitar el ejecutor.

Instala el [verificador del sitio](verifier.es.md) fuera del despliegue de actores. Aloja el [registro de Pods](../src/pods/mod.rs), valida la admisión y publica pruebas firmadas con sus propias credenciales. Exige la [prueba de gestión](../src/runner/management.rs) del intento concreto con una vigencia máxima de diez segundos. Usa `podUid` nulo en el sujeto y la identidad completa de la cuenta en `runner`. Verifica la autoridad exclusiva sobre el controlador, la denegación del acceso directo, las pruebas negativas, la revisión y la aceptación del propietario. El array `pods` contiene como máximo un Pod efectivo verificado con su recibo. Usa un array vacío solo si el observador independiente acredita la ausencia. Autoriza la limpieza por separado. Nunca deduzcas estos controles de las etiquetas ni del Job enviado.

Al reducir o retirar permisos, deja de publicar la concesión anterior, bloquea las ediciones en cola y las acciones indirectas del controlador en el clúster, cierra los flujos e invalida la caché. Mantén el Pod en funcionamiento. Un archivo de corta vigencia por sí solo no garantiza la retirada inmediata. Confirma el traspaso solo tras conciliar las operaciones emitidas y descartar otras rutas de acceso mediante RBAC y controladores. El [adaptador de Helm](helm/README.es.md) requiere su propio administrador, credenciales y base de datos. El operador genera por separado la configuración del verificador. Incluye ambos adaptadores en los costes del sitio cuando se usen.

### Pruebas del host y de la pasarela

El generador del operador inicializa el ConfigMap `actors-host-evidence` en `actors-system` con un objeto `proofs.json` indexado por intento y después por `management`, `activate`, `running` o `destroyed`. Cada valor es un JWT ES256 compacto del verificador independiente del sitio. Usa conjuntos JWKS separados por dominio de confianza. La ausencia o caducidad de las pruebas impide la activación o renovación. Un retraso al propagar el ConfigMap puede impedir el uso de este perfil. No amplíes la vigencia para compensarlo.

La [comprobación del ejecutor](../src/runner/client.rs) exige el emisor `litek8s.dev/site-verifier`, la audiencia única `litek8s.dev/actors/runner`, `iat`, `nbf`, `exp` con un máximo de 30 segundos de vigencia, el `check` exacto y un `subject` con tenant, placement, attempt, generation, templateDigest, jobUid, accountUid y podUid. Usa null para un Pod aún sin vincular. La activación y renovación requieren el entorno `bundled-ipv4-crun` y las comprobaciones `rbac`, `singleServer`, `workerGuard`, `imageTrusted`, `bridgeTls`, `dnsRestricted`, `noAlternateRoute`, `gatewayBinding` y `workloadIsolated`. La destrucción exige `stopped` y `workspaceRemoved`. Nunca deduzcas estas afirmaciones de una carga o un manifiesto de entrada.

### Entrega en la pasarela

Usa las funciones de firma dentro de la pasarela o ejecuta el adaptador opcional del host con `litek8s-actors bridge --config bridge.json`. Este último añade un quinto proceso. Mantenlo dentro del límite de confianza de la pasarela y vincúlalo solo a la interfaz local. Extrae `signerConfig` del plan del puente como `bridge.json`. Usa el JWKS del clúster registrado, la clave P-256 PKCS#8 de la pasarela y su ID real. Coloca al lado `bridge-tls.json` con propósito `bridge`, dirección de escucha `127.0.0.1:19444`, `allowedHosts` igual a `["127.0.0.1:19444"]`, `allowedOrigins` igual a `[]` y solo la huella mTLS de Agentgateway para `service/agentgateway` con rol `gateway`. Emite el certificado de servidor para `localhost`. El adaptador usa PEM de cliente y CA distintos para `readiness` y `connector` en `/etc/actors/tls`. Registra esos certificados como `service/gateway` con rol `gateway` en el coordinador y el conector respectivamente. Verifica que DNS, raíces de confianza, dirección de origen y acceso privado del host coincidan con el plan.

El servicio de escucha de confianza elimina las cabeceras de identidad entrantes y reenvía solo `POST /v1alpha1/operations` por mTLS. Agentgateway reconstruye la cabecera Authorization con el token verificado y envía el cuerpo JSON habitual `{"attempt":"a-..."}` al firmante. Esta lectura devuelve 503 hasta que el ejecutor vincule un Pod de forma independiente. Reintenta solo la lectura de disponibilidad antes del plazo. Incluye `proposal` y más tarde `operationId` en el nivel superior para el flujo de inventario. El adaptador envía una prueba firmada aparte al punto de disponibilidad interno del coordinador. Ni este punto ni el conector reciben el JWT del Job. Nunca reintentes automáticamente el envío.

El puente debe validar la proyección con las claves del clúster inscrito y observaciones recientes del ejecutor. Descarta las cabeceras de identidad y credenciales del solicitante. Firma el método, ruta, destino y cuerpo canónico exactos para una solicitud al conector. Inyecta solo la prueba firmada en el cuerpo y usa el certificado de cliente de la pasarela. El conector y el coordinador la verifican. El coordinador consume cada valor único una sola vez. Una copia del token aún podría reutilizarse mientras siga activo el Pod de confianza. Este ensayo no acredita cargas no fiables o vinculadas al emisor.

## Comprobar y revertir

Ejecuta las comprobaciones de acceso desde un cliente con conectividad privada. El directorio de certificados contiene `server-ca.pem` y los PEM combinados independientes `operator.pem`, `requester.pem` y `unassigned.pem`. El último enlaza con la CA de actores y carece de permiso para la bandeja de entrada. La prueba requiere kubectl, acceso de lectura y suplantación para verificar los permisos del ejecutor. Nunca lee Secrets.

Para medir memoria o rendimiento, genera el manifiesto en el equipo de compilación antes de instalar los binarios. Desde la raíz del repositorio, usa un directorio privado existente en `$TRIAL` y ejecuta los siguientes comandos.

```sh
dev/cargo build --release --locked --manifest-path extensions/actors/Cargo.toml --bins \
  --message-format=json > "$TRIAL/cargo.jsonl" &&
python3 -IB extensions/actors/tests/site/builds.py < "$TRIAL/cargo.jsonl" > "$TRIAL/builds.json"
```

Conserva el manifiesto junto a los artefactos de confianza y cópialo al entorno de prueba. La herramienta comprueba el perfil de publicación, la optimización y las aserciones de depuración. El muestreador verifica el SHA-256 de cada `/proc/PID/exe` antes y después de la medición. Para Agentgateway 1.8.1 usa la suma oficial fijada por arquitectura. Sin evidencia de compilación, usa el ensayo solo para comprobar el comportamiento. Ejecuta los comandos siguientes desde `extensions/actors`.

```sh
python3 tests/site/live.py management --site "$SITE" --url "$ACTOR_URL" \
  --operator-certs "$CERTS" --kubeconfig "$FIXTURE_CONFIG" --context "$FIXTURE_CONTEXT" \
  --cluster-uid "$CLUSTER_UID"
python3 tests/site/cost.py trusted-http-adapter coordinator="$C" runner="$R" connector="$A" \
  gateway="$G" verifier="$V" inventory="$I" bridge="$B" \
  --builds "$TRIAL/builds.json" > "$TRIAL/idle.json"
```

Repite la comprobación con `trusted-http` solo tras preparar la ejecución. En Linux indica los PID distintos del coordinador, el ejecutor, el conector, la pasarela, el verificador independiente y el inventario. El proceso de firma independiente requiere `trusted-http-adapter` y `bridge="$B"` como en el ejemplo. Usa `trusted-http` sin `bridge` solo cuando la firma se realiza dentro de la pasarela. Cada proceso adicional necesita una entrada de compilación verificada con el nombre del rol, por ejemplo `--extra notify="$M"` para el emisor. En gestión usa `management coordinator="$C"`.

El muestreador lee los contadores de cada proceso y del host cada segundo durante cinco minutos. Publica el subtotal de cuatro roles, el de la extensión con el verificador y el firmante, y el global con el inventario y los procesos adicionales. Calcula la mediana de las sumas simultáneas, cuenta la pasarela completa una vez y separa el tiempo de CPU de los hijos ya recogidos, como las sondas. La prueba falla si falta un proceso, cambia el PID o se pierde un intervalo. Mide por separado los Jobs breves y los auxiliares de ejecución. La memoria del host es la total menos la disponible e incluye actividad ajena. Registra una base comparable para estimar el coste adicional cuando la pasarela ya existía. Una sola muestra no acredita el sitio.

Antes de sustituir o retirar componentes, bloquea las nuevas autorizaciones, revoca las concesiones temporales, drena los Jobs, concilia las operaciones inciertas, exporta pruebas y guarda copias de las bases de datos y claves bajo custodia separada. Conserva las restricciones del host hasta confirmar la destrucción. Mantén bloqueado el sitio si faltan pruebas. Revoca las credenciales de servicio y los enlaces RBAC dedicados. Conserva los PVC cifrados según la política de retención. Elimina solo recursos dedicados y conserva el puente compartido preexistente. Confirma DNS, la aplicación ajena y el funcionamiento normal del clúster antes de declarar finalizada la retirada.

## Comparar niveles de integración SaaS

Desde `extensions/actors`, ejecuta `python3 -IB tests/site/saas.py "$BINARY"` con la ruta absoluta del binario de actores compilado, OpenSSL y Python con TLS 1.3. La prueba usa servicios locales privados, certificados desechables y bases de datos nuevas. Compara un servidor HTTP sin modificar tras una entrada autenticada con el proceso nativo de inventario. La primera aplicación expone una ruta directa accesible de forma deliberada. El informe registra solo pruebas del acceso y rechaza clasificar la ruta como protegida. La prueba de inventario rechaza escrituras directas de actores, inquilinos incorrectos y revisiones obsoletas. Confirma deduplicación, cierre, cargo final, historial de recuperación y reinicio. Ningún resultado acredita el control de salida de un Deployment de larga duración. Exige una identidad de carga verificada por separado, rutas privadas obligatorias y revocación antes de afirmar esa protección.

## Ensayar la habilitación y la reversión en privado

Desde `extensions/actors`, ejecuta `python3 -IB tests/site/lifecycle.py "$BINARY"` con OpenSSL y Python enlazado con TLS 1.3. Para medir el arranque, añade `--builds "$TRIAL/builds.json"` y, si cambia el binario, `--candidate-builds "$TRIAL/candidate-builds.json"`. Usa `--candidate "$CANDIDATE"` para probar otra compilación compatible. De forma predeterminada se prueba un cambio de configuración con el mismo binario. La prueba solo utiliza credenciales temporales, diarios SQLite, un kubeconfig vacío y conexiones locales.

El ensayo registra los actores en gestión, rechaza el arranque si se comparten claves de firma o faltan pruebas y después habilita el servicio interno HTTP de confianza. Comprueba la separación de roles y el rechazo de peticiones sin firma. Cancela un lanzamiento revisado antes de activar el Job, interrumpe el drenado, comprueba el rechazo de una reversión prematura, reinicia el perfil de ejecución y simula únicamente la confirmación del ejecutor de que no hay recursos. Verifica que no quedan operaciones abiertas antes de revertir. Los certificados de servicio anteriores deben perder acceso y el puerto interno debe cerrarse. La decisión y el historial deben conservarse al revertir y restaurar una copia actualizada tras el drenado. La retirada verifica el cierre de puertos y la eliminación de la instalación temporal. Se prueba un servicio local independiente en ocho etapas. El informe indica los requisitos de disponibilidad y clúster sin medir. Nunca uses este procedimiento para restaurar una copia antigua sobre un diario activo.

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
