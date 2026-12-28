# Diario opcional en PostgreSQL

[English](POSTGRES.md) · [Migración](migrations/postgres.sql) · [Prueba de fallos](tests/site/postgres_trial.py)

La compilación predeterminada con SQLite no incluye el controlador de PostgreSQL. Desde este paquete ejecuta `../../dev/cargo build --locked --features postgres --bin litek8s-actors`. Usa un primario privado con confirmaciones duraderas, copias cifradas y una base independiente para cada ámbito de seguridad. Revoca los privilegios públicos de conexión y creación de esquemas. Excluye los roles de las aplicaciones y del proveedor de identidad. Crea dos roles de conexión independientes, `actors_provision` y `actors_runtime`, sin herencia, propiedad ni administración. Ejecuta la migración como propietario independiente del esquema. Exige certificados de cliente verificados, una CA dedicada y el rol como CN del certificado.

Añade estos campos a una configuración completa del coordinador. Las rutas son relativas al archivo. Guarda cada cadena y su clave privada en un PEM restringido. El certificado del servidor debe cubrir el nombre DNS o la IP configurados.

```json
{"database":"@postgres","postgres":{"host":"db.actors.internal","port":5432,
 "database":"actors","user":"actors_runtime","ca":"db-ca.pem",
 "identity":"runtime.pem","writerEpoch":1}}
```

1. Comprueba los datos fijados con `preflight --config site.json`. La verificación local no comprueba la disponibilidad de la red.
2. Solo para un inquilino nuevo, prepara una copia protegida con el rol y las credenciales de aprovisionamiento. Ejecuta `provision-postgres --config provision.json` una vez. Retira el PEM de aprovisionamiento. Nunca vuelvas a aprovisionar para resolver una interrupción.
3. Inicia `coordinator --config site.json` con las credenciales de ejecución. Comprueba el diario y la época en las integraciones. Un inquilino ausente, una identidad TLS incorrecta, un formato desconocido, la pérdida de conexión o un escritor obsoleto impiden el acceso. No se crea un diario local. Mantén una base de inscripción independiente y revocaciones coherentes en cada nodo. La captura local opcional es incompatible con este modo.

Cada transacción reconstruye en memoria el estado SQLite de un inquilino a partir de PostgreSQL. La publicación compara atómicamente la versión, el resumen y la época originales. Solo una confirmación positiva permite enviar. Ante un fallo, consulta la solicitud original y concilia con el proveedor. Nunca asignes una clave de sustitución. Reemplazar la fila completa limita este ensayo a **32 MiB por inquilino**. Supervisa `octet_length(payload)` y suspende nuevas operaciones con margen para la conciliación.

Antes de una sustitución planificada, drena escritores, bloquea su red y sus credenciales, verifica la posición duradera final y promueve solo una copia actualizada. El propietario del esquema incrementa la época de cada inquilino afectado antes de admitir nuevos escritores. Una copia antigua o dos primarios independientes pueden perder revocaciones y duplicar efectos. Mantén el bloqueo hasta demostrar la integridad del historial independiente. Los comandos de custodia de SQLite no recuperan esta base. La conmutación automática y la disponibilidad entre sitios siguen sin validarse.

## Verificación desechable

Usa PostgreSQL 16 o 17 con TLS, Python 3.12 y OpenSSL 3 sin privilegios de administrador. Define `PG_BIN` con el directorio de binarios. En Linux inserta el destino musl entre `target` y `debug`.

```sh
../../dev/cargo build --locked --features postgres --bin litek8s-actors --example postgres-trial
python3 -B tests/site/postgres_trial.py --pg-bin "$PG_BIN" target/debug/litek8s-actors target/debug/examples/postgres-trial
```

El programa crea un primario temporal, certificados de rol y una copia física verificada. Enfrenta solicitudes por el último presupuesto, descarta una respuesta cifrada de confirmación, interrumpe un escritor durante la publicación, restaura la copia y comprueba credenciales, versiones y resúmenes incorrectos. Nunca usa una conexión preconfigurada.
