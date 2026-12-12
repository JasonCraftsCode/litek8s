# Cifrado de objetos de la API en el WAL independiente

`litek8s apiserver --data-dir DIR --encryption-provider-config FILE` cifra los valores de los objetos de API seleccionados en `DIR/objects.wal`. La política se lee al inicio y requiere almacenamiento persistente. La misma política funciona para…
[Raft integrado](raft-encryption.md) y [etcd externo](etcd-encryption.md).
Cada backend utiliza su propio formato duradero.

El archivo utiliza el esquema Kubernetes v1.33.13 `apiserver.config.k8s.io/v1` `EncryptionConfiguration`. El WAL soporta `aesgcm` con claves de 16 o 32 bytes codificadas en base64, y `identity` para texto sin formato. El inicio rechaza las claves AES de `aescbc`, `secretbox`, `kms` y 24 bytes. El primer proveedor en la regla de coincidencia escribe nuevos registros. Cuando AES-GCM es lo primero, su primera clave cifra nuevos registros y cualquier clave con nombre en la regla puede descifrar sus registros coincidentes. Los registros de texto sin formato para un recurso seleccionado requieren un proveedor `identity` en esa regla. Los recursos fuera de la política utilizan texto plano.
[Configuración de cifrado Kubernetes v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/server/options/encryptionconfig/config.go)

Utilice nombres de recursos en plural, como `secrets`, `deployments.apps` y `widgets.example.org`, para un CRD. Las comodas son `*.` para el grupo principal, `*.example.org` para un grupo específico y `*.*` para todos los grupos. Incluya excepciones explícitas antes de cualquier comodín que las cubra. Utilice `events` para Eventos en ambos grupos de API. Mantenga los nombres de las claves únicos dentro de la lista de proveedores de cada recurso. Utilice un nombre y material de clave nuevo para cada rotación. Rote las 200,000 cifrados bajo la misma clave, siguiendo las directrices de rotación upstream de AES-GCM con nonce aleatorio. Registre las adiciones, compacciones y escrituras realizadas por cualquier otro servidor utilizando esa clave. [Directrices del proveedor de Kubernetes v1.33](https://v1-33.docs.kubernetes.io/docs/tasks/administer-cluster/encrypt-data/#available-providers)

El formato en disco es específico para los WAL de litek8s. Cada registro seleccionado incluye un envoltorio AES-GCM con versión y un nonce aleatorio por cada registro encriptado. El nombre de la clave visible, el recurso, el namespace, el nombre del objeto y la versión del recurso forman parte de los datos autenticados. Los valores del objeto y los registros de eliminación de recursos seleccionados utilizan la misma ruta de encriptación en las adiciones y la compresión. La longitud del archivo, el orden de los registros y la existencia de los objetos son visibles. El formato protege los valores individuales en reposo. Trate el directorio WAL como almacenamiento de confianza para el orden de reproducción y la integridad. Las respuestas de la API, la memoria del proceso, otros datos del servidor, como las claves TLS, y los artefactos escritos de forma independiente, como las exportaciones y los registros, tienen sus propios controles de acceso.

## Activar el cifrado y migrar los datos existentes

Manten la política para que solo la pueda leer la cuenta de servicio y almacena copias de seguridad de ella por separado de las copias de seguridad de WAL. Por ejemplo, genera la primera clave en un directorio protegido y establece la política para cifrar los Secrets:

```sh
umask 077
wal_key="$(openssl rand -base64 32)"
cat > encryption.yaml <<EOF
apiVersion: apiserver.config.k8s.io/v1
kind: EncryptionConfiguration
resources:
- resources: [secrets]
  providers:
  - aesgcm:
      keys:
      - name: key-2026-01
        secret: ${wal_key}
  - identity: {}
EOF
unset wal_key
```

1. Detenga el servidor de API independiente y haga una copia de seguridad del directorio de datos. Mantenga un único escritor por directorio de datos. Reinicie utilizando las opciones existentes y agregue `--encryption-provider-config /absolute/path/to/encryption.yaml`.
2. La startup reproduce todo el WAL utilizando los lectores configurados, y luego reescribe los registros en vivo a través de los proveedores de escritura actuales. Sincroniza el nuevo archivo, reemplaza de manera atómica `objects.wal`, y sincroniza el directorio antes de servir. Esto preserva las versiones de los objetos y la revisión de el almacén. Al igual que con los reinicios de WAL ordinarios, los clientes de observación más antiguos pueden recibir mensajes `410 Gone` y relistar. Una reescritura de la startup utiliza espacio en disco temporal para un WAL adicional compactado.
3. Verifique que el servidor alcance el estado de preparación y que la API devuelva los objetos y valores esperados. En un entorno de prueba temporal, examine el WAL con `grep -aF 'litek8s:wal:aesgcm:v1:' DIR/objects.wal` y confirme que un valor de prueba conocido no esté presente. Después de un reinicio exitoso, elimine el proveedor `identity` para los recursos que requieren cifrado en la lectura. Reinicie para aplicar la política más estricta.

La migración reemplaza el WAL en vivo. Las copias de seguridad, instantáneas del sistema de archivos, volcado de memoria y bloques del archivo antiguo podrían aún contener texto plano. Maneje esas copias de acuerdo con su sensibilidad original.

## Rotación, copias de seguridad y recuperación

1. Detén el servidor. Mantén una copia WAL consistente y la política que la utiliza. Agrega una clave nombrada fresca primero dentro de `aesgcm.keys`. Conserva la clave anterior y cualquier otra clave necesaria para leer los registros. Reinicia y verifica la preparación y la legibilidad. La compresión de inicio mueve los objetos en vivo a la primera clave.
2. Tras un reinicio exitoso, el WAL activo solo necesita la nueva clave para esa regla. Realice una copia de seguridad de la nueva WAL activa y la política de coincidencia antes de retirar la clave antigua de la configuración en ejecución. Mantenga las claves mientras se conserven las copias de seguridad que las necesiten.
3. Para una restauración de copia de seguridad, detenga el servidor y conserve el directorio de datos actual antes de modificarlo. Restaure el directorio de datos quiesced y utilice la política y las claves originales que se utilizaron para esa copia de seguridad. Verifique la preparación y revise los objetos representativos. Realice una restauración de una copia aislada primero al probar. Conservar el resto del directorio de datos preserva la identidad del cluster, incluyendo las claves de firma del CA y las cuentas de servicio.

El inicio y la exportación sin conexión descartan un registro WAL final sin terminar como una anexión interrumpida. Registros completos inválidos, versiones desconocidas de registros encriptados, claves faltantes y fallas de autenticación detienen el inicio antes de la compresión. Un archivo `objects.wal.tmp` obsoleto contiene datos en espera y puede ser reconstruido a partir de `objects.wal`. Si el inicio falla, conserve el WAL en vivo y corrija la política o restaure una copia de respaldo conocida. Eliminar la bandera de encriptación cuando persisten registros encriptados también detiene el inicio. Un error de I/O de anexión devuelve un error al llamador de la API y bloquea las escrituras futuras hasta el reinicio. Los anexos anteriores en una operación de múltiples objetos ya pueden ser confirmados. La creación o actualización de un evento pueden confirmarse antes de escribir su representación API adicional. La eliminación de registros de eventos registra la marca de tiempo de eliminación antes de eliminar ambas representaciones. Después del reinicio, la limpieza se reanuda a partir de ese registro y elimina las dos copias por UID. Mientras las escrituras están bloqueadas, `/readyz` devuelve `503 Service Unavailable` y el punto final de integraciones informa `storageReady: false`. Las anexiones rutinarias utilizan el modelo de durabilidad existente del sistema operativo del WAL. Los límites de compresión y migración se sincronizan con el disco.

## Revertir los cambios

Para revertir una clave, coloque la clave anterior primero y mantenga la nueva clave como lector hasta que el reinicio y la reescritura tengan éxito. Para regresar intencionalmente a texto plano, detenga el servidor y coloque `identity: {}` primero en cada regla afectada. Deje los proveedores y las claves AES-GCM antiguas en la regla para que todos los registros puedan ser leídos. Reinicie con la bandera de cifrado y verifique los objetos WAL y API reescritos. Detenga nuevamente antes de eliminar la bandera o utilizar una versión binaria anterior. Se requiere la misma reescritura en texto plano antes de importar el WAL a Raft o utilizar `litek8s storage export-local --wal` para preparar una migración a etcd. Aplique los controles de acceso apropiados al WAL en texto plano resultante y a la exportación.

## Medir el coste de la escritura y la reproducción

Ejecuten estos pares contra la misma versión de compilación en un host silencioso. Los informes de Criterion registran el tiempo de escritura para cada creación y el tiempo de inicio para la reproducción, más la compresión de un WAL de 10,000 objetos. Los casos encriptados utilizan AES-256-GCM y seleccionan cada ConfigMap en la carga de trabajo.

```sh
cargo bench --bench micro -- 'store/(create/wal|open_wal)'
```

Realice al menos tres pruebas emparejadas y registre la mediana, la dispersión y el delta absoluto. Utilice el mismo sistema de archivos y condiciones de caché para todas las pruebas. Los sobres añaden un número aleatorio, una etiqueta de autenticación y un overhead de codificación Base64. El inicio también autentica los registros antiguos y cifra una nueva instantánea. Esta prueba evalúa la ruta de almacenamiento. Utilice la API emparejada y las comprobaciones de huella digital.
[Especificación 12](specs/12-kubernetes-workflow-coverage.md) para la prueba de extremo a extremo.
