# Cifrado de objetos de la API en etcd externo

Inicie el servidor API respaldado por etcd con `--encryption-provider-config FILE`. Esto usa el [Kubernetes EncryptionConfiguration schema de la política WAL](wal-encryption.md), selectores de recursos y orden de proveedor. Utilice `aesgcm` con teclas de 16 o 32 bytes y `identity` para leer o escribir texto sin formato. Use un nombre único y material nuevo para cada rotación. Proteja el archivo de directiva y mantenga copias recuperables de las claves por separado de todas las instantáneas etcd. Siga la misma cadencia de rotación de cifrado de 200.000 que el WAL, incluidas todas las escrituras, importaciones y reescrituras API bajo cada clave. El selector canónico `events` protege ambas copias almacenadas de un Evento.

Cada valor protegido incluye su objeto JSON completo, incluyendo datos, metadatos, anotaciones y campos gestionados. Las claves de etcd y los metadatos de MVCC siguen siendo visibles. El valor utiliza el envoltorio AES-GCM de Kubernetes y autentica la ruta completa de la clave de etcd. litek8s mantiene su propio esquema de claves y la codificación del objeto JSON. Mueve los datos entre los backends utilizando el método documentado.
[procedimiento de archivo y almacenamiento](kubernetes-integrations.md#migración-sin-conexión)
[Transformador AES-GCM ascendente](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/storage/value/encrypt/aes/aes.go) ·
[Autenticación de clave etcd ascendente](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/storage/etcd3/store.go)

## Activar el cifrado y migrar los valores en uso

1. Haz una copia de seguridad del prefijo etcd y la identidad local API. Prepare una política con los recursos seleccionados, un escritor de AES-GCM y un lector `identity` posterior para el texto plano existente. Con esa política, el API puede leer texto sin formato y escribir valores cifrados. El inicio verifica cada objeto en vivo antes de servir. Claves faltantes e incorrectas, texto cifrado no válido o un lector de texto plano que falta dejan de iniciarse.
2. Detenga todos los frontends de API que utilicen el prefijo. Ejecute la reescritura con las mismas opciones de conexión de etcd que utilizan los servidores de API. Omita `--etcd-api-endpoint`.

   ```sh
   litek8s storage rewrite-etcd --data-dir /srv/litek8s/lab \
     --etcd-endpoints=https://etcd1.example:2379 --etcd-prefix=/clusters/lab \
     --etcd-ca-file=/etc/litek8s/etcd-ca.pem \
     --etcd-cert-file=/etc/litek8s/etcd-client.pem --etcd-key-file=/etc/litek8s/etcd-client.key \
     --encryption-provider-config /etc/litek8s/encryption.yaml
   ```

   El comando obtiene la licencia del escritor del servidor API y verifica la instantánea activa antes de escribir. Solo reemplaza los valores escritos con un proveedor o clave diferente, comparando la revisión original y el token del escritor en cada transacción. Si cualquiera de las dos copias de un Evento con el mismo UID necesita ser reescrita, ambas copias reciben la misma nueva revisión en una sola transacción que verifica ambas revisiones originales. Esto preserva la fuente del Evento lógico, sus finalizadores y cualquier eliminación pendiente. Si se interrumpe o se bloquea, se ejecuta el comando nuevamente con los lectores originales. Se omiten los reemplazos completados al reintentar.
3. Vuelve a empezar con la misma política. Verifica la disponibilidad y lee objetos representativos. Haz que los observadores vuelvan a listar después de un cursor expirado. Las listas continuas y precisas utilizan la revisión almacenada de etcd, por lo que conserva los lectores para las versiones que aún son accesibles.
   [procedimiento de compactación](#compactar-antes-de-retirar-un-lector) antes
   Eliminando el lector de texto plano.

## Resolver errores al reescribir Events

Si `rewrite-etcd` reporta una autoridad de importación heredada invertida, mantenga todas las interfaces de API detenidas. Ejecute `storage import-etcd --repair-event-order` con el archivo de respaldo original, el mismo prefijo y una política que pueda leer todos los valores activos. La reescritura mantiene ambas filas originales de Event disponibles para la reparación. Utilice todos los lectores antiguos al intentar la reescritura, ya que otras filas podrían ya haber sido rotadas. Si un binario anterior reescribió la pareja y la reparación rechaza esas filas, restaure una copia de respaldo anterior a una instancia de etcd aislada.
[Reparación de evento fuera de línea](kubernetes-integrations.md#migración-sin-conexión)

La configuración predeterminada de `--max-request-bytes` en etcd es 1.572.864 bytes (1,5 MiB). Una solicitud emparejada debe ajustarse tanto a los valores codificados, incluyendo los encabezados de cifrado, como a ambas rutas de clave, las comparaciones de revisión y los escritores, y el encabezado de solicitud interno de Raft de etcd. Dos valores que se ajustan por separado pueden superar este límite cuando se combinan. Si una solicitud emparejada falla, el error identifica el Event en ambos grupos de API y reporta el tamaño de la transacción protobuf antes de que etcd agregue su encabezado interno.

Para un rechazo de tamaño, aumente `--max-request-bytes` en todos los miembros etcd en servicio hasta por encima del tamaño informado con espacio para el sobre Raft y cualquier metadatos de autenticación. Asegúrese de que los proxies en la conexión etcd también acepten la solicitud completa de gRPC. Aplique la configuración a través del procedimiento de mantenimiento etcd, luego vuelva a ejecutar el mismo comando sin conexión con el mismo prefijo, política y lectores, y el mismo indicador de archivo y reparación para una importación. Un rechazo de tamaño no compromete ninguna copia. Un reintento omite las reescrituras completadas y reanuda una importación de su marcador de progreso existente. Elevación etcdEl límite de 's todavía requiere que la transacción se ajuste litek8s's 16 MiB gRPC límite de mensajes. Mantenga los lectores existentes si la reescritura no puede terminar.
[Límite de tamaño de la solicitud de etcd](https://etcd.io/docs/v3.6/dev-guide/limit/)
[etcd 3.6.5 manejo de solicitudes](https://github.com/etcd-io/etcd/blob/v3.6.5/server/etcdserver/v3_server.go#L683-L712)

## Compactar antes de retirar un lector

Después de la revisión, revise la versión original de etcd proveniente del encabezado de una solicitud de rango lineal contra el prefijo. Ejecute estos comandos utilizando la identidad de mantenimiento y la configuración de punto final para ese cluster de etcd. Coordine la compresión con cada cliente de etcd, ya que se aplica a todo el cluster. Los cursores de lista antiguos reciben un código HTTP 410 después de la compresión.

```sh
revision=$(etcdctl get /clusters/lab/ --prefix --consistency=l --keys-only --limit=1 -w json |
  jq -er '.header.revision | select(. > 0)') &&
  etcdctl compact "$revision"
```

litek8s añade un desplazamiento por prefijo a las revisiones brutas de etcd al reportar la `resourceVersion` de Kubernetes. Este desplazamiento es cero en un prefijo no importado. La importación establece el desplazamiento a la revisión del archivo de origen para mantener las versiones de los recursos en el destino por encima de las del origen. litek8s resta el desplazamiento al resolver lecturas históricas contra etcd. Siempre proporcione a `etcdctl compact` la revisión del encabezado original del rango.

La revisión abarca los valores de objetos actuales. Los valores anteriores pueden persistir en el historial de etcd, WALs, instantáneas y bloques de almacenamiento. Siga los procedimientos de mantenimiento de etcd para la compresión y desfragmentación, y conserve o elimine las copias de seguridad más antiguas, de acuerdo con los requisitos de su contenido.
[Mantenimiento etcd](https://etcd.io/docs/v3.6/op-guide/maintenance/)

## Rotar claves, restaurar una instantánea o volver al texto sin cifrar

Para rotar una clave, coloque la nueva clave primero y conserve todas las claves necesarias para las lecturas en vivo e históricas. Proporcione la política y sus claves localmente en cada frontend. La identidad del frontend etcd compartido no contiene políticas ni claves de cifrado. Ejecute la misma operación de reescritura, reinicio y verificación de acceso a través de cada frontend. Una vez que [las revisiones anteriores se hayan comprimido](#compactar-antes-de-retirar-un-lector), elimine la clave antigua de la política de servicio. Mantenga cualquier clave requerida por las copias de seguridad retenidas.

Recupera la instantánea en un cluster etcd aislado utilizando un incremento de revisión y `--mark-compacted`. Conserva el prefijo etcd original, ya que está autenticado mediante el cifrado. Copia la identidad de la API respaldada a un directorio de datos fresco y proporciona la política y las claves que leen la instantánea. El marcador de la parte posterior en el directorio de origen lo vincula a su ID original del cluster etcd. Verifica la disponibilidad, los objetos legibles y las listas de clientes antes de reanudar el tráfico. [Procedimiento de recuperación](kubernetes-integrations.md#migración-sin-conexión)
[Actualización de la versión de etcd](https://etcd.io/docs/v3.6/op-guide/recovery/)

Para volver al formato de texto plano, mueva `identity` al principio de cada regla afectada y mantenga sus claves AES-GCM como lectores. Ejecute la reescritura silenciosa y verifique los valores actuales. Comprima las revisiones anteriores antes de eliminar la bandera de cifrado. Utilice un binario que entienda las reescrituras de Event emparejadas al servir un prefijo que contenga esos registros.

`storage import-etcd` y `storage export-etcd` aceptan la misma bandera `--encryption-provider-config`. Una importación encriptada utiliza los proveedores de escritura del destino. Para una importación que se restaura, conserve el archivo original y todos los lectores de los objetos ya confirmados. Los archivos exportados son de texto plano y se crean con el modo `0600`; protégalos como si fuera los datos descifrados. [Comandos de migración](kubernetes-integrations.md#migración-sin-conexión)

## Validación de la pieza 14c

Ejecutar en un entorno Linux desechable y silencioso con etcd, etcdctl y etcdutl **3.6.5**, kubectl **v1.33.13**, Python 3, OpenSSL, jq y Cargo. Utilizar el [fixture](../../bench/etcd-encryption-e2e.sh) del revision candidato para todas las ejecuciones. Preparar los binarios de lanzamiento con la misma herramienta, flags de compilación, arquitectura y configuración de PGO. Utilizar directorios de destino de Cargo propiedad de la cualidad y estado de fixture fresco para cada invocación. Construir cada revisión de litek8s con el comando `dev/cargo build --release --locked --bin litek8s` del checkout candidato, y registrar su tamaño de binario y SHA.

| Binario | Revisión | Modo de prueba |
| --- | --- | --- |
| Especificación fija 12 (base) | `9957e58db63f89eb5461bc0b66014456870ce702` | `plain` |
| Pieza 14a | `fc3ac990cb49196d4f69b17945b5ede99b07b7c0` | `plain` |
| Candidato para la pieza 14c | Registrar la implementación completa. | `plain`, `encrypted` |
| Stock kube-apiserver | `v1.33.13` | `upstream` |

```sh
export ETCD_ENCRYPTION_SAMPLES=1000
bench/etcd-encryption-e2e.sh plain /absolute/bin/litek8s-fixed
bench/etcd-encryption-e2e.sh plain /absolute/bin/litek8s-14a
bench/etcd-encryption-e2e.sh plain /absolute/bin/litek8s-14c
bench/etcd-encryption-e2e.sh encrypted /absolute/bin/litek8s-14c
bench/etcd-encryption-e2e.sh upstream /absolute/bin/kube-apiserver-v1.33.13
```

Todos los modos utilizan la misma versión de etcd mTLS, la misma cantidad de muestras, la misma carga de trabajo de API Secret, el control de ConfigMap, la restauración de snapshots y el cliente de sincronización de HTTPS. El candidato verifica la exclusión de escritores, la migración en texto plano y la idempotencia, las lecturas de claves antiguas durante la rotación, las listas fijadas por revisión durante el reinicio, los eventos de “watch”, la relist al restaurar, la rechazo de valores ilegibles y las importaciones y exportaciones. Kubernetes estándar utiliza reemplazos de API para migrar y las mismas políticas de AES-GCM para verificar la semántica de almacenamiento y lectura.

En el prefijo importado, la prueba de fixture ejecuta una prueba de Cargo que revoca inmediatamente el Lease de la escritura offline tras su primera sustitución. La prueba verifica que la siguiente escritura esté protegida y que la reescritura de la CLI reescriba el valor antiguo restante, preservando la revisión de modificación de etcd del valor ya migrado. Posteriormente, comprime la revisión de etcd original, reinicia utilizando solo la nueva clave y verifica que una lista histórica previamente legible ahora devuelve un código HTTP 410. Un caso separado con el mismo UID interrumpe una reescritura emparejada, la reanuda y verifica los payloads, finalizadores y la intención de eliminación a través de etcd y los archivos WAL. La prueba también rota las claves en dos frontends con archivos de política locales separados y verifica el reenvío y la conmutación de fallos del escritor.

Repita las comparaciones de litek8s durante al menos tres pruebas emparejadas, rotando el orden de ejecución. Guarde las muestras JSON de la configuración, las SHAs y las versiones de las herramientas. Informe la mediana, la dispersión y el delta absoluto para las operaciones de escritura y escritura-para-observación (p50/p99) y las operaciones por segundo por fase. Compare el texto plano candidato con cada control de texto plano y el texto plano candidato con el texto plano candidato. Registre la duración de la instantánea y la escritura, así como el tiempo de inicio a estado de funcionamiento, con la misma población de objetos. También ejecute las pruebas de regresión para WAL independiente y etcd externo.

```sh
cargo nextest run
bench/etcd-integration-e2e.sh /absolute/bin/litek8s-14c
bench/perf-compare.sh --pairs 3 9957e58db63f89eb5461bc0b66014456870ce702
bench/perf-compare.sh --pairs 3 fc3ac990cb49196d4f69b17945b5ede99b07b7c0
```

Registra el proceso y los costos totales de los recursos, así como el saldo restante.
[Puertas Spec 12](specs/12-kubernetes-workflow-coverage.md#criterios-de-validación-y-consumo-de-recursos)
con la evidencia de revisión del candidato.
