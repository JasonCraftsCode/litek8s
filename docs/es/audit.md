# Registro de auditoría de las peticiones a la API

Habilitar el registro de auditoría en un servidor utilizando `--audit-policy-file` y `--audit-log-path`. El servidor lee una política de auditoría `audit.k8s.io/v1` (YAML o JSON) al inicio y añade un evento de Kubernetes `audit.k8s.io/v1` por línea. La política y la semántica de las etapas siguen Kubernetes v1.33.13.
[Coincidencia de políticas](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/audit/policy/checker.go) · [Etapas de solicitud](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/endpoints/filters/audit.go) · [Autenticación fallida](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/endpoints/filters/authn_audit.go) · [Identidad X.509](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/authentication/request/x509/x509.go)

```sh
litek8s install server \
  --audit-policy-file /etc/litek8s/audit-policy.yaml \
  --audit-log-path /var/log/litek8s/audit.jsonl \
  --audit-log-maxsize 100 --audit-log-maxbackup 7 --audit-log-maxage 14
```

Un nuevo servicio de instalación de `litek8s install server` utiliza una política integrada que solo utiliza metadatos en `<data-dir>/audit.jsonl`. El sistema de registro integrado rota a 16 MiB y conserva hasta tres copias de seguridad. Utilice `--disable-audit` para desactivarlo o especifique las banderas de la política y el sistema de registro. Las definiciones de servicio existentes conservan la configuración de auditoría seleccionada. Utilice `--default-audit` para activar la auditoría al iniciar `litek8s apiserver` directamente.

El servidor valida la política y abre el archivo antes de servirlo. Las claves de política desconocidas fallan en la validación. Reiniciar para recargar una política. En los clusters HA, configure cada servidor API y recoja su archivo por separado. Si tanto los peers de entrada como los de servicio auditan una solicitud reenviada, sus eventos comparten un `auditID`.

## Ejemplo de política

Establecer reglas específicas para Secretes y solicitudes que incluyen otros credenciales, antes de las reglas generales. Esta política registra los accesos a Secretes y otras operaciones comunes como metadatos. Elimina la etapa de entrada para reducir el volumen. Cualquier solicitud que no coincida con ninguna regla se omite.

```yaml
apiVersion: audit.k8s.io/v1
kind: Policy
omitStages: [RequestReceived]
rules:
- level: Metadata
  resources:
  - group: ""
    resources: [secrets, serviceaccounts/token]
  - group: authentication.k8s.io
    resources: [tokenreviews]
- level: Metadata
  verbs: [create, update, patch, delete, deletecollection]
```

La primera regla que coincida gana. Las reglas pueden coincidir con usuarios, grupos, verbos, espacios de nombres, grupos de API, recursos, subrecursos, nombres de recursos o URLs no recursos. Una regla con `None` omite el registro. `Metadata` registra la URI, el verbo, el usuario autenticado, el usuario impersonado (cuando corresponda), las direcciones de origen, la referencia de objeto y el resultado HTTP. `Request` también incluye el objeto de solicitud decodificado o la corrección para las solicitudes de recursos. `RequestResponse` añade el objeto de respuesta en búfer. Los eventos de visualización, los datos de transmisión y los cuerpos de respuesta proxiedos se excluyen. Las respuestas en búfer de más de 8 MiB o el tamaño de rotación configurado, el que sea menor, omiten el objeto de respuesta. Si un evento serializado con su objeto de solicitud o respuesta aún excede el tamaño de rotación configurado, el escritor omite `responseObject` y luego `requestObject` (registrando `audit.litek8s.dev/response-object` / `audit.litek8s.dev/request-object: omitted: size limit`), de modo que se conserva el resultado de la auditoría. Establezca `omitManagedFields: true` a nivel de política o regla para eliminar los campos gestionados de los objetos de API en los eventos de solicitud y respuesta. La política verifica al usuario autenticado antes de la simulación. Las identidades de certificados del cliente registran `CN`, `O` grupos, `user.uid` de un atributo sujeto `1.3.6.1.4.1.57683.2` (el UID de Kubernetes v1.33.13 se lee por defecto), y `user.extra["authentication.kubernetes.io/credential-id"]` (`X509SHA256=<sha256>`). Un valor vacío, no-cadena, o repetido de ese atributo falla la autenticación. El OID de userid heredado `0.9.2342.19200300.100.1.1` no es el atributo que Kubernetes lee. Una regla de `resourceNames` observa `metadata.name` de un selector de campo utilizando escapes estándar (`\,`, `\=`, `\\`), por lo que una coma escapada en otro término no elimina el nombre.

La URI de la solicitud incluye su cadena de consulta y los nombres de los objetos. Evite incluir credenciales en las URL o en los nombres. El registro del cuerpo puede revelar secretos, payloads de tokens o credenciales almacenados en otros objetos. Los registros de metadatos incluyen el código de estado HTTP y, en caso de un error de estado de Kubernetes, su estado y razón. El mensaje y los detalles pueden incluir los datos de entrada y se excluyen de `responseStatus`. `sourceIPs` incluye los encabezados de reenvío suministrados y el socio de la conexión. Confíe únicamente en las direcciones reenviadas cuando un proxy de confianza gestiona esos encabezados.

## Etapas y gestión de archivos

- `RequestReceived` se registra antes de la autorización y enrutamiento.
- `ResponseStarted` registra el resultado de HTTP al comienzo de una respuesta de larga duración, como watch, exec, log, port-forward o `GET /litek8s/v1/logs` con `follow=true`. Después de v1.33.13 `WithFailedAuthenticationAudit` de Kubernetes, la autenticación fallida produce solo esta etapa (sujeto a `omitStages`) y omite `RequestReceived` y `ResponseComplete`. El evento de metadatos de Stock registra `responseStatus` `status=Failure`, `reason=Unauthorized`, `message=Unauthorized` y `code=401`. En `RequestResponse`, la acción también almacena el estado 401 generado como `responseObject`.litek8s mantiene esa secuencia de etapas, registra las categorías de credenciales intentadas (`basic`, `bearer`, `access_token`, `x509`) con valores de credenciales omitidos, y no almacena cuerpos de solicitud o respuesta.
- `ResponseComplete` registra el resultado HTTP final. Para “watch”, “exec”, “log”, “port-forward”, “upgrades” y `GET /litek8s/v1/logs?follow=true`, se registra cuando el flujo finaliza o el cliente se desconecta. Un seguimiento de registro que aún está activo no se ha completado.
- `Panic` registra una sensación de pánico interna tras el inicio del procesamiento de auditoría.
- La configuración global y la regla `omitStages` se combinan. Si la interfaz frontal está habilitada, refleja el encabezado `Audit-ID` suministrado o genera uno para la correlación. El controlador interno escribe y las RPCs de Raft eluden la auditoría de las solicitudes HTTP. Las solicitudes privadas rechazadas producen registros de metadatos separados.

Los nuevos archivos se crean con el modo `0600` y los directorios que faltan con el modo `0700`. El servidor gira a `--audit-log-maxsize` MiB (100 por defecto), y nombra las copias de seguridad utilizando una marca de tiempo UTC, como `audit-2026-12-01T17-00-00.000.jsonl`. `--audit-log-maxbackup` limita el número de copias de seguridad y `--audit-log-maxage` limita su edad en días. Cero significa ilimitado. La retención se aplica al inicio y después de la rotación. Si el complemento al nuevo archivo falla, las copias de seguridad elegibles aún se eliminan y una limpieza que no puede terminar permanece pendiente hasta una escritura posterior. Los errores de mantenimiento de retención se registran y cuentan en `apiserver_audit_error_total` sin dejar caer un evento adjunto o rechazar solicitudes. Use una ruta separada por servidor y deje que litek8s gire el archivo activo. Escribe completo cuando es aceptado por el sistema operativo. El sumidero no sincroniza cada evento.

El modo predeterminado `--audit-log-mode blocking` espera a la escritura del archivo local y sirve la solicitud si esa escritura falla. `blocking-strict` devuelve un código HTTP 500 antes de enrutar si falla la escritura de un evento `RequestReceived` seleccionado. Mantener esta etapa al usar el modo estricto. Los fallos posteriores no pueden revertir una respuesta de API o una mutación ya aplicada. Los eventos de cierre de flujo se encolan sin esperar y pueden ser descartados si la cola está llena. El servidor emite diagnósticos limitados en la ruta `apiserver_audit_event_total`, sin incluir los payloads de eventos, y reporta `apiserver_audit_error_total`, `apiserver_audit_requests_rejected_total`, `litek8s_audit_log_queue_dropped_total`, y `/metrics`.  Activar alertas en caso de fallos y asignar espacio en disco para el volumen de la política. Los errores recientes de entrega también aparecen como `AuditSinkUnhealthy` en `/litek8s/v1/security`.

La salida de archivos locales utiliza JSON v1 con rotación basada en el tamaño. La entrega de webhooks de auditoría es un seguimiento separado.

## Verificación

`cargo test --test audit` simula solicitudes HTTP reales y un archivo temporal para la identidad, la redacción de secretos, la filtración de resultados, el filtrado por etapas, la desactivación de la observación, la rotación, y los dos modos de fallo de los "sinks".

Ejecuta la prueba de referencia emparejada con una compilación de lanzamiento y un binario base opcional. Utiliza una variable temporal `LITEK8S_HOME` y WAL, envía escrituras de Secret sintéticas a través de una conexión persistente, verifica ambos eventos por escritura, y reporta la latencia (p50/p95/p99) y los bytes por escritura. `--in-memory` elimina el costo de WAL. Utiliza `--rotate-mib 1` para medir la rotación durante la carga de trabajo. La prueba verifica los registros tanto en el archivo activo como en las copias de seguridad rotadas durante esta ejecución.

```sh
python3 bench/audit-log.py target/release/litek8s --pairs 3 --writes 1000
```

Para comparar con Kubernetes estándar, inicia un servidor API v1.33.13 desechable con la política de ejemplo y las banderas de registro local. Elimina la línea `omitStages` global para que ambas etapas sean visibles. Repite el proceso con litek8s, utilizando un contexto de administrador autenticado para cada servidor.

```sh
kubectl --kubeconfig "$TEST_KUBECONFIG" create secret generic audit-reference \
  --from-literal=sample=synthetic-audit-reference-value --dry-run=server
jq -c 'select(.objectRef.resource == "secrets" and .verb == "create") |
       {auditID, stage, user, objectRef, responseStatus, requestObject, responseObject}' "$AUDIT_LOG"
```

Los registros para esa solicitud deben incluir un ID de auditoría y reportar al actor autenticado. La finalización debe nombrarse `audit-reference` y reportar HTTP 201. Ambos registros deben omitir los objetos de solicitud y respuesta.
