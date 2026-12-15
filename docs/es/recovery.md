# Conjuntos de recuperación sin conexión

Usa `litek8s server recovery` con el servidor detenido. Los comandos funcionan
sin API y nunca inician las cargas restauradas. Usa un equipo de confianza,
un directorio privado y un sistema de archivos externo montado que admita
cambios de nombre atómicos, bloqueos y fsync. Conserva el conjunto anterior,
sus claves y su lector hasta que el sustituto supere el simulacro.

## Capturar un punto de consistencia

1. Detén todas las escrituras. Registra por separado el número de la última
   escritura confirmada, las sumas de verificación del Secret y de los datos
   y el resumen de la imagen. Detén a la vez la base de datos, el registro,
   la plataforma de desarrollo y OpenBao. Exporta cada servicio con su
   herramienta de copia. Guarda las claves de almacenamiento separadas del
   archivo de configuración. Incluye las versiones de los proveedores, las
   CA de confianza, la configuración de los pares y los argumentos de inicio.
2. Detén el servidor e inspecciona su identidad y almacenamiento. Si usas
   cifrado, añade `--encryption-provider-config ARCHIVO` al inventario, la
   exportación y la restauración. Conserva ese archivo exacto por separado.
   El conjunto registra su resumen SHA-256.
3. Incluye todos los PV, incluso los retenidos y sin vincular. El inventario
   muestra el UID del PV, el espacio de nombres, nombre y UID de la solicitud,
   el controlador CSI y su identificador. Un PV vinculado ausente o una
   solicitud incompatible detiene la exportación. Sigue el
   [procedimiento para volúmenes locales](local-volumes.md) para crear un tar.
   Para CSI, exporta la instantánea fuera del nodo con el controlador o copia
   la aplicación sin escrituras. Un identificador por sí solo no permite
   recuperar un almacenamiento perdido.

```sh
umask 077
openssl rand -out /secure/offline.key 32  # una vez por conjunto, custodiar fuera de la copia
litek8s server recovery inventory --data-dir /srv/litek8s > inventory.json
```

Usa el resumen de la CA, la revisión y el UID del PV en `plan.json`. Este
ejemplo incluye un volumen y una base de datos. Proporciona ambos mapas de
forma explícita. Usa `{}` solo si no existen dependencias de ese tipo.
El operador identifica las dependencias de las aplicaciones y garantiza la
consistencia de las exportaciones. Cada archivo declarado debe existir y
tener contenido. Las rutas indican archivos normales del equipo de
exportación. El campo `point` identifica una transacción, fecha o instantánea.

```json
{
  "ca_sha256": "REPLACE_FROM_INVENTORY",
  "revision": 123,
  "configuration": "/private/server-config.tar",
  "last_write": 42,
  "volumes": {
    "pv-data": {"volume_uid":"REPLACE_FROM_INVENTORY","path":"/private/data.tar","point":"write 42","format":"tar","reader":"tar"}
  },
  "applications": {
    "database": {"path":"/private/db.dump","point":"write 42","format":"pg_dump custom","reader":"pg_restore 17"}
  }
}
```

```sh
litek8s server recovery export --data-dir /srv/litek8s --plan plan.json --quiesced \
  --set /backup/site-42 --key-file /secure/offline.key > receipt.json
litek8s server recovery verify --set /backup/site-42 --key-file /secure/offline.key
```

Mantén los comprobantes e informes privados. Cada conjunto utiliza AES-256-GCM
con valores aleatorios independientes, nombres de bloques derivados de la
clave y sumas de verificación por componente. El manifiesto autenticado
`manifest.v1` se publica al final. Repite la misma exportación para reanudar
una carga interrumpida. Se comprueban los bloques existentes y se rechaza
sobrescribir un conjunto completo. La verificación revisa todos los bytes
y el almacén lógico sin conectarse al clúster. No valida formatos de
aplicaciones ni recupera claves externas perdidas. Usa otro conjunto y otra
clave para cada copia terminada.

## Actualizar una instantánea de Raft con pocas escrituras

Detén primero las escrituras de la aplicación. Usa un contexto administrativo
fijado al **líder en ejecución**. Comprueba el contexto y el socket de Docker
antes de usar clientes. El endpoint TLS comprueba la autorización `post` para
la ruta no asociada a recursos. Solo devuelve el miembro y el índice aplicado.

```sh
printf '{}' | kubectl --context "$LEADER_CONTEXT" create --raw /apis/server.litek8s.dev/v1/snapshot -f -
```

El endpoint espera una instantánea nueva con el número de objetos incluso
por debajo del umbral automático. Detén ese miembro, ejecuta el inventario
y la exportación con `--raft` y confirma que el índice cubre el de la respuesta.
Reactiva el miembro antes de detener otro. Tras una restauración, el primer
`--cluster-init` publica una instantánea indexada y purga el registro inicial
antes de admitir pares. Si se interrumpe, repite con los mismos parámetros y
directorio. Conserva `raft/seed-pending` hasta que lo elimine el servidor.

**Transición anterior.** El lector actual admite un WAL de 0.2.28 detenido
en texto claro aunque no exista el archivo de bloqueo. Sin el número de
objetos de una instantánea antigua de Raft no se puede demostrar que esté
completa. No añadas el número a mano ni uses esa instantánea como copia de
actualización de HA. Antes de la primera actualización, programa una ventana
de mantenimiento, detén las escrituras, guarda fuera del nodo copias cifradas
de todos los miembros detenidos y de la aplicación, y ensaya la versión
original en una red aislada. Usa otra copia aislada del cuórum completo
con los lectores candidatos, verifica las escrituras confirmadas y las
identidades, solicita una instantánea nueva con recuento y prueba el conjunto
de recuperación. Un líder 0.2.28 carece de este endpoint. La primera transición
requiere validación sin conexión antes de confiar en las actualizaciones
graduales. Nunca uses el ejecutable anterior con datos convertidos. Consulta
los [límites entre versiones](release-compatibility.md).

## Restaurar en un equipo aislado

Bloquea el acceso al clúster original, a los servicios de escritura, a los
planos de control de la nube y al almacenamiento de producción antes de
restaurar. Aísla la red y el almacenamiento de forma independiente.
`--fenced` y `--quiesced` son confirmaciones del operador. El exportador WAL
también adquiere el bloqueo del servidor.

```sh
litek8s server recovery restore --set /backup/site-42 --key-file /secure/offline.key \
  --output /private/drill-42 --fenced > restore.json
```

El destino debe ser nuevo. Tras restaurar, `server/` contiene la identidad y
el almacén del servidor. Se recuperan también la configuración original en
`configuration` y archivos independientes en `volumes/<pv>` y
`applications/<nombre>`. No se ejecuta nada de la copia. Restaura esos archivos
en almacenamiento **nuevo** con los lectores indicados, reproduce la topología
o vincula nuevas solicitudes y revisa la configuración antes de iniciar
controladores. Nunca reutilices un identificador CSI activo.

- **WAL** restaura los objetos activos con su revisión original y mantiene el
  máximo de revisiones. Usa el directorio del servidor recuperado con la misma
  [política WAL](wal-encryption.md).
- **Raft** requiere `--raft` en el inventario y la exportación. Usa un miembro
  detenido con una instantánea reciente que indique el número de objetos. El
  punto de recuperación corresponde al índice y la revisión de la instantánea
  aplicada del comprobante. Se excluyen las entradas posteriores. Rechaza una
  instantánea anterior al punto de recuperación de la aplicación. Inicia **un**
  servidor restaurado con `--cluster-init` y la [política Raft](raft-encryption.md)
  correspondiente. Incorpora los nuevos pares. Se descartan los mandatos,
  miembros, registros y procesos anteriores.
- **etcd externo** usa la instantánea lógica del flujo aislado
  [storage export-etcd](kubernetes-integrations.md#etcd-externo).
  Proporciona `--etcd-archive ARCHIVO` al inventariar y exportar junto con el
  directorio de identidad correspondiente. El operador debe asociar el archivo
  a la identidad correcta. Importa el `etcd.json` restaurado en un prefijo
  vacío y aislado con `storage import-etcd`. Protege los archivos intermedios
  en texto claro. Conserva las instantáneas nativas de etcd por separado para
  la recuperación completa con [aumento de revisión y compactación](etcd-encryption.md).

## Dominios de fallo del almacenamiento

| Almacenamiento | Topología y resistencia | Ampliación, instantáneas y clones | Cifrado y retención |
| --- | --- | --- | --- |
| Temporal | Vida del Pod o nodo | Recrear, sin instantáneas persistentes | Política del nodo, descartar al finalizar |
| Local integrado | Un nodo y disco, sobrevive a la sustitución del Pod | Comprobar capacidad del disco y copiar a otra solicitud | Cifrar disco y copia, guardar una copia separada |
| Sistema de archivos compartido | Pérdida de cliente si el servidor sobrevive | Funciones del servidor o de CSI | Comprobar cifrado de red y disco y política de copias del servidor |
| CSI replicado | Solo fallos de réplica o zona documentados | Ampliación, instantáneas y clones según el controlador | Claves del controlador, política de borrado y copia independiente |
| CSI de nube | Límites del volumen y zona del proveedor | API del proveedor y del controlador, verificar copia entre zonas | Custodiar acceso a claves y copia fuera del dominio de fallo |

Cambiar la StorageClass predeterminada afecta a las solicitudes nuevas.
Antes de cambiar el escritor de una existente, restaura o copia en una
solicitud nueva compatible y verifícala. Prueba el controlador con el
[entorno de instantáneas CSI](../../bench/csi-snapshot-restore-e2e.sh).
Detén y aísla el sustituto antes de revertir. Conserva por separado las
escrituras posteriores al cambio y concílialas antes de reactivar el original.

## Simulacro programado

Ejecuta [el simulacro](../../bench/recovery-drill.sh) desde un programador
externo en un equipo desechable sin acceso al origen. Cambia la ruta de
salida en cada ejecución.

```sh
FENCED_RESTORE_HOST=yes bench/recovery-drill.sh /backup/site-42 /secure/offline.key \
  /secure/targets.json /secure/app-probe /private/run-42 /secure/storage-policy.yaml
```

Omite el último argumento si no usas cifrado de almacenamiento. El ejecutable
de confianza recibe `start OUTPUT`, `check OUTPUT` y `stop OUTPUT`. Gestiona
el servicio aislado, la restauración mediante el controlador y la limpieza.
Usa `OUTPUT/staged`, el kubeconfig y el socket de Docker aislados del entorno.
Comprueba primero el contexto y el socket. En `check`, lee un Secret, calcula
el resumen de sus bytes decodificados y de los datos recuperados, descarga la
imagen del registro aislado y realiza una petición real a la aplicación.
Imprime un objeto JSON con `secret_sha256`, `data_sha256` (hexadecimal en
minúsculas), `pulled_digest` (`sha256:…`), `http_status` y `last_write` numérico.
Evita incluir credenciales en los informes. El archivo de objetivos debe
contener los dos resúmenes esperados, `image_digest`, `head_write`,
`max_lost_writes` y `max_seconds`. El script comprueba HTTP 200, las pruebas
y la última escritura. Guarda en `report.json` el tiempo en segundos y las
escrituras perdidas. Un fallo en la prueba o un objetivo incumplido hace
fallar el simulacro. Nunca autoriza el cambio a producción.
