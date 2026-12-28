# Verificador del sitio para Jobs protegidos

[English](verifier.md) · [Ensayo del sitio](README.es.md) · [Agentgateway](../gateway/README.es.md)

Inicia el [servidor nativo del sitio](../site-server/README.es.md) con `LITEK8S_ACTOR_VERIFIER=/etc/litek8s-actors-verifier/verifier.json`. El verificador se ejecuta en el servidor de la API de Linux y comprueba de forma independiente las acciones del coordinador. Solo el operador del servidor controla la clave de firma, el socket local, el registro y los certificados de Kubernetes. El ensayo requiere un nodo crun IPv4, un espacio de nombres de Jobs, un inquilino, un propietario aceptado, procfs de Linux, nftables y Python con TLS 1.3. El verificador necesita acceso al proceso del servidor, los metadatos de crun y los directorios de los Pods. Incluye el servidor y sus sondas temporales en las mediciones.

## Preparar la configuración del operador

Compila el cliente `site-verifier control` desde la raíz con `dev/cargo build --locked --release --manifest-path extensions/actors/Cargo.toml --bin site-verifier`. Desde `extensions/actors`, parte de la [configuración del sitio](site.example.json) y una copia privada de la [configuración del operador](verifier.example.json). Proporciona los UID reales, el SHA-256 aprobado del ejecutable del servidor, la ruta absoluta del fichero de PID, la raíz de crun que contiene `containers`, `sandboxes` y `volumes`, el directorio `pods` del nodo, el ejecutable nft y la ruta de configuración de salida que se usa al arrancar. Verifica por separado la aceptación del responsable y la identidad del administrador antes de registrarlas. Restringe el directorio del socket y de la base de datos a ese único operador, con modo 0700.

```sh
python3 -B deploy/verify_site.py --site "$SITE" --operator "$OPERATOR" \
  --webhook-ca "$WEBHOOK_CA" --out "$TRIAL/verifier"
```

El directorio nuevo contiene una lista de Kubernetes exclusiva para el operador y tres archivos para el host. Revisa `operator.json` frente al contexto desechable y los UID verificados de forma independiente de `kube-system` y del espacio de Jobs. Una vez creados los espacios de gestión e inicialización, instala la lista antes de desplegar HTTP de confianza. Volver a aplicarla reinicia la publicación de pruebas. Drena primero las operaciones. El webhook solo intercepta cambios de la cuenta `litek8s-actors-runner` del coordinador en Jobs y ServiceAccounts de `actors-jobs`. El servidor de la API de Kubernetes debe poder alcanzar el servicio de escucha local `127.0.0.1:19443`. Los demás usuarios, incluido el administrador del clúster, conservan sus accesos cuando se detiene el verificador.

Instala `host.json`, `webhook.json` y la [sonda del host](verify_host.py) revisada en `/etc/litek8s-actors-verifier`. El servidor debe ser propietario de los directorios con modo 0700 y de los archivos con modo 0600. Reserva `verifier.json` hasta tener todas las dependencias. Prepara primero estos archivos.

- Usa `kubernetes-ca.pem` y dos archivos independientes con el certificado y la clave privada, `verifier-client.pem` e `inspector-client.pem`. Los usuarios de Kubernetes son `actors-site-verifier` y `actors-site-inspector`. Evita que pertenezcan a grupos privilegiados. El inspector obtiene el inventario del espacio dedicado independientemente de los permisos mediados. El mediador comprueba los permisos efectivos sobre Pods, las autorizaciones acumuladas del ejecutor, los espacios y el nodo designados y la configuración de admisión. En el espacio del sistema solo puede modificar el ConfigMap de pruebas ya creado.
- Proporciona `coordinator-ca.pem` y `coordinator-client.pem`. Fija ese certificado como `service/verifier` con rol `verifier` en el `server.json` del coordinador. Comprueba el DNS privado y las rutas a `actors-internal.actors-system.svc:9443` desde el host. El verificador lee `GET /v1alpha1/assignments` y puede enviar `POST /v1alpha1/events` para una concesión de supervisión activa.
- Usa una clave P-256 PKCS#8 independiente `verifier-key.pem` y un conjunto público `verifier-jwks.json` con identificador `site-1`. Monta solo ese conjunto público en el coordinador. Define `webhook.pem` y `webhook-key.pem` como cadena y clave del servidor con SAN de IP `127.0.0.1`, firmadas por la CA incluida en el webhook. Proporciona `gateway-ca.pem` para el puente.
- Tras verificar la procedencia y aprobación de la imagen de trabajo, publica `image.json` con la referencia exacta por digest en `image` y `validUntil` en segundos Unix. Retirar ese archivo bloquea la activación y renovación incluso para imágenes en caché.

Define `VERIFIER` como la ruta del cliente de control y `SOCKET` como `/var/lib/litek8s-actors-verifier/control.sock`. Publica `verifier.json` en último lugar mediante un cambio de nombre atómico dentro del directorio privado. El servidor nativo detectará el archivo. Nunca inicies un segundo verificador. Comprueba el socket de control, la asignación vigente, el nodo, los permisos de la cuenta, el webhook, el Job, la cadena de propietarios del Pod y su plantilla efectiva. La sonda comprueba el ejecutable fijado y exige que `agentGatewayService` sea `agentgateway.actors-system.svc:9443`. Prueba el DNS restringido por TCP y UDP, el rechazo de HTTPS sin autenticar a través del puente, la identidad del entorno aislado y ambas familias de enganches nft. Al destruir el entorno también comprueba los directorios de ejecución y de trabajo. Un formato desconocido de crun o nft bloquea las pruebas.

## Probar y retirar el acceso

Para un Job de confianza revisado que espere su segunda aprobación, ejecuta lo siguiente desde el entorno aislado con credenciales explícitas del operador. La sonda comprueba la concesión firmada vigente y las denegaciones de acceso directo. Pide al servidor de la API una modificación simulada del controlador que debe rechazar la admisión.

```sh
python3 -B tests/site/verifier_live.py --kubeconfig "$FIXTURE_CONFIG" --context "$FIXTURE_CONTEXT" \
  --cluster-uid "$CLUSTER_UID" --namespace-uid "$JOBS_UID" --verifier "$VERIFIER" \
  --socket "$SOCKET" --attempt "$ATTEMPT"
```

Solo para un ensayo desechable de retirada, repite con `--withdraw-attempt "$ATTEMPT"`. Esta operación registra una retirada real. Comprueba que el UID original sigue en ejecución tras caducar la autorización temporal y que se conserva el registro de auditoría. Mantén el controlador del Job bajo la autoridad del administrador. El ensayo conserva el controlador y el Pod.

Usa `"$VERIFIER" control --socket "$SOCKET" --request "$REQUEST"` con una solicitud JSON privada. `{"action":"history"}` devuelve la auditoría del administrador. Para seleccionar un Pod importado, añade primero sus valores exactos de `clusterUid`, `namespaceUid`, `namespace`, `name`, `uid` y `access` al array `imports` del operador. Genera el Role con nombres concretos en ese espacio independiente y [retira y vuelve a publicar la inscripción](../site-server/README.es.md) con la selección actualizada. Envía el traspaso con propietario y revisión esperada coincidentes.

```json
{"action":"handoff","change":{"pod":{"clusterUid":"c","namespaceUid":"n","namespace":"shop","name":"only-this","uid":"p"},"owner":{"tenant":"shop-8","human":"user/mira"},"access":"readOnly","expectedRevision":0,"reason":"observación aprobada","includeReplicas":false}}
```

Instala los permisos adicionales específicos antes de ampliar a `fullControl`. Para reducir o retirar con `none`, modifica primero el registro y después restringe el Role subyacente. Conserva la selección `none` para inspección hasta la confirmación y luego elimina cualquier Role y enlace obsoletos. La respuesta devuelve la concesión nueva y `confirmed:false`. Envía esa concesión exacta en `grant` con la acción `drained` y después `confirm`. La autorización firmada puede seguir visible hasta diez segundos desde el inicio de la retirada. La confirmación espera a su caducidad, el bloqueo del intento, la retirada de los permisos previos de admisión, las revisiones finales de acceso y la conciliación de cambios enviados. Un controlador asociado, la caducidad del Job, la gestión por una versión instalada, una autoridad duplicada o un resultado desconocido dejan el traspaso incompleto. Nunca elimines un controlador para forzar la confirmación.

Las solicitudes opcionales `mediate` requieren un JWKS independiente en `policyKeys` y una `authorization` ES256 firmada por la autoridad de políticas de actores. Exige emisor `litek8s.dev/pod-policy`, audiencia única `litek8s.dev/pod-mediator`, vigencia máxima de diez segundos, actor `sub`, `serviceAccount` del ejecutor autenticado, `decision` igual a `allow`, `jti` único, la concesión exacta `grant` y la acción tipada `action` del [mediador](../src/pods/operations.rs). Los cambios requieren además un `approvalId` exacto. El comando local devuelve una sola instantánea verificada al observar un Pod. No exporta un flujo continuo para actores. Omite las claves de políticas si falta esa integración independiente. Mantén el bloqueo ante pruebas ausentes, cambios inciertos o un traspaso incompleto.

## Prueba activa de rutas y matriz de fallos

Ejecuta la [sonda activa](../tests/site/egress_live.py) por separado antes de habilitar un destino protegido. Usa un entorno Linux aislado, un kubeconfig explícito con API local y un Job en ejecución registrado de forma independiente en el host aprobado. La sonda necesita `/usr/bin/nsenter` y permiso para entrar en el espacio de red fijado. Conserva el sistema de archivos del host y nunca ejecuta código de la carga. Solo dirige las pruebas a la API local y al puente privado configurado.

```sh
python3 -IB tests/site/egress_live.py --kubeconfig "$FIXTURE_CONFIG" --context "$FIXTURE_CONTEXT" \
  --cluster-uid "$CLUSTER_UID" --namespace-uid "$JOBS_UID" --name "$POD" --uid "$POD_UID" \
  --host /etc/litek8s-actors-verifier/host.json
```

La sonda comprueba el UID efectivo, el contenedor, el proceso del host y las reglas nft antes y después del tráfico. Exige la denegación del DNS restringido por TCP y UDP desde el Job y un desafío TLS del puente. Abre un puerto temporal en el puente, verifica su accesibilidad desde el host y exige que la conexión desde el Job agote el plazo. La ausencia del servicio o una conexión rechazada no acreditan el descarte de paquetes. Repite la prueba tras aplicar una NetworkPolicy permisiva en el entorno desechable y después de reiniciar o revertir el servidor. El resultado solo cubre este host y esta carga. No acredita la contención de Deployments en general, TAP de máquinas virtuales, particiones ni varios nodos.

| Control ausente o modificado | Resultado exigido |
| --- | --- |
| RBAC, servidor único, rutas IPv4 incluidas, ejecutor crun o puente aprobado | Bloquea la preparación o retén las pruebas de activación y ejecución. |
| Pod duplicado, UID antiguo, imagen sin aprobar, interfaz adicional, CNI, IPv6, red del host, puerto reenviado o huésped compartido | Retén las pruebas y mantén el bloqueo de ejecución. |
| Regla nft ausente, marca cambiada, EtherType ambiguo, fuga DNS, puerta de enlace ausente o puerto directo accesible | Rechaza la calificación. Una NetworkPolicy permisiva no anula los requisitos del host. |
| Prueba caducada, gestión retirada, admisión ausente o destrucción sin confirmar | Rechaza el envío o la sustitución. La ausencia en la API no acredita la limpieza. |

Si la cancelación se confirma antes del acuse de activación, el coordinador registra `activationWithheld` y el ejecutor comprueba la plantilla suspendida y una observación reciente sin Pods. No se autorizó la ejecución. Si la activación pudo haberse completado, mantén la exigencia de destrucción tras reinicios. Una respuesta de activación perdida nunca prueba que la carga no se ejecutó.

Si el proceso termina o el intento se detiene antes del primer informe de ejecución, el coordinador aún puede recuperar la identidad del Pod para la limpieza. El verificador debe haber registrado ese Pod exacto antes de la parada. Firma una nueva prueba de gestión con la revisión actual `stoppingRevision`, el recibo original de control total y `cleanupAuthorized: false`. El coordinador registra `cleanupPodBound` sin habilitar el envío. La eliminación requiere una decisión de limpieza nueva e independiente y un control de admisión. Si falta la concesión original, cambia el Pod o se produce un traspaso, el intento queda bloqueado hasta que el operador lo concilie.

Un Job puede terminar antes de que cambie la prueba firmada del Pod. La falta de una prueba de ejecución o un Job ya terminado bloquean el envío de inmediato. Si el Pod estaba vinculado y quedó bloqueado, el verificador, el webhook de admisión y el ejecutor impiden eliminarlo durante un máximo de diez segundos. Una prueba nueva para la revisión exacta de parada puede conciliar una salida anterior solo si coinciden la concesión de gestión original, el Pod, la plantilla, la condición del Job, la fase terminal y el resultado del contenedor. La hora de salida no puede ser posterior al bloqueo según el reloj del diario. La auditoría conserva el bloqueo original y un evento `terminalAfterFence` por separado. La conciliación nunca autoriza otra ejecución. Sin estas pruebas, el resultado permanece bloqueado y puede realizarse la limpieza verificada habitual al final del plazo de observación.

Si pudo haber activación, el coordinador comprueba el informe `cleaned` del módulo ejecutor con pruebas independientes del servidor. Este vuelve a leer la lista vacía de Pods firmada y la prueba de destrucción del entorno de ejecución y del espacio de trabajo de la misma actualización. Deben coincidir la revisión de parada, la asignación, el UID original del Pod y el periodo de validez. Un montaje obsoleto, la ausencia de pruebas o una interrupción al rotar claves devuelven `503 unverified_cleanup`. El intento permanece detenido, impide su sustitución y puede volver a observarse al reanudarse la publicación.

## Enviar una señal clasificada

El administrador puede enviar una solicitud `observe` por el mismo socket privado de control. Esta entrada está reservada a un adaptador de fuentes de confianza. Nunca concedas el socket a un supervisor. El adaptador debe autenticar sus fuentes, seleccionar el Pod vigente por UID y quitar texto original, cadenas de consulta, credenciales y etiquetas antes del envío. Los marcadores de registro solo sirven de indicio. Solo una decisión verificada de la política puede aportar una denegación y el identificador estable de la transferencia.

```json
{"action":"observe","signal":{"run":"support-41","attempt":"attempt-1","generation":1,
 "podUid":"pod-uid","grantRevision":1,"eventId":"observation-1","sequence":1,
 "occurredAt":1900000000,"source":"logs","marker":"westLookup"}}
```

Sustituye los valores de ejemplo por la asignación vigente y la hora Unix. La secuencia empieza en uno por intento y abarca todas las fuentes. Conserva el identificador y el cuerpo íntegro en cada reintento. Usa `logs` para `westLookup`, `stockChecked` o `restrictedLead`. Para `monitoring`, elige `resourceSpike`, `workerHealthy`, `sourceLost` o `resynchronized`. Para `denials`, usa `transferBlocked` e incluye `transferId`. Se rechazan señales con más de 30 segundos de antigüedad, horas futuras, campos desconocidos o cambios de Pod o de permiso. Un salto de secuencia o `sourceLost` bloquea las intervenciones automáticas hasta una resincronización explícita. Restaura la cobertura solo tras verificar el nuevo punto de partida.

El verificador comprueba la ubicación vigente, el comprobante de gestión y la protección del host antes del envío al coordinador interno. El coordinador vuelve a verificar la aprobación, los permisos, la asignación y la prueba firmada de la carga. El ensayo usa el espacio dedicado al ejecutor. Los Pods importados, ocultos o de solo lectura no admiten intervenciones. Esta interfaz no instala recopiladores de registros ni sensores en el host.
