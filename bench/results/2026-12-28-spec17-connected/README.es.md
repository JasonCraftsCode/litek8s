# Especificación 17 · Jobs de revisión conectados en ARM64

[English](README.md) · [Datos de Rig](rig.json) · [Datos de Pi](pi.json) · [Reproducción](replay.sh) · [Despliegue](../../../extensions/actors/deploy/review.es.md)

Cada una de las dos primeras máquinas virtuales nuevas de Ubuntu ejecutó un único Job de revisión aprobado. Tanto Rig 0.47.2 como Pi 1.12.0 con Node 24.21.0 completaron cuatro llamadas al [modelo simulado con mTLS](../../../extensions/actors/tests/site/review_model.py). Cada uno leyó el código sintético de Rust, propuso cambiar la constante de existencias de 2 a 3, solicitó la prueba fijada y devolvió el texto final. La prueba quedó pendiente de una decisión independiente. Estas ejecuciones no usaron proveedores comerciales, compilaciones sin conexión, publicaciones ni repositorios reales.

Cada sitio ejecutó el servidor con su verificador integrado, el coordinador y Agentgateway en Pods distintos, una aplicación de inventario y clientes de eco desechables. El modelo privado escuchaba en el puente de la máquina virtual, en 10.42.0.1 y el puerto 19447. El coordinador conservó el certificado de cliente del modelo. El trabajador usó un token proyectado para la pasarela. El ensayo ejecutó el SDK real en un proceso hijo con Landlock y seccomp dentro del contenedor del trabajador. Las solicitudes del modelo y del espacio de trabajo pasaron por la ruta instalada de Agentgateway.

El [ensayo](../../../extensions/actors/tests/site/review_pod_trial.py) rechazó la autoaprobación, exigió un voto independiente, observó un Job y un Pod y verificó las firmas del sitio con una clave pública desechable. Exigió una ejecución correcta y la destrucción del espacio de trabajo antes de leer el resultado con la identidad del solicitante. Ambas máquinas usaron la misma clave de solicitud, por lo que coinciden los identificadores lógicos de ejecución. Cada una tuvo su propio clúster, Pod, plazo y referencia de prueba vinculada. Los informes conservan los resúmenes de las exportaciones privadas. Omiten las credenciales, el contenido del proyecto, los tokens firmados sin procesar y las exportaciones originales. Los contadores de uso son sintéticos. Estas pruebas funcionales no miden la calidad del modelo ni comparan el rendimiento.

## Seguimiento con repositorio fijado

El [tercer sitio](rig-pinned.json) usó los controles de revisión y exportación de `c68cd6e4`. Las vistas previas por HTTPS y MCP de gestión tenían contenido idéntico, incluida la base de Git aprobada y la omisión del intérprete de comandos opcional. La vista previa dejó vacía la bandeja de revisión. Repetir la solicitud devolvió la solicitud existente. El revisor vio una referencia y su voto vació la bandeja. Tras la limpieza correcta, el solicitante obtuvo el parche vinculado y la solicitud de prueba. La [herramienta de cronología](../../../extensions/actors/deploy/review-timeline.es.md) coteja esas referencias con la exportación privada.

Un observador de la máquina virtual tomó muestras de cgroup v2 y procfs a intervalos de 25 ms e identificó el trabajador por el UID del Pod. El trabajador y su SDK de Rig usaron 35.603 µs de CPU (36 ms redondeados al alza) y alcanzaron un máximo de 4.648.960 bytes de memoria contabilizada. La última muestra en vivo registró 53.370 bytes enviados por la interfaz eth0 del Pod. Este contador incluye la sobrecarga de los protocolos de red, puede omitir tráfico posterior a la última muestra y excluye el enlace entre el coordinador y el modelo. Los datos corresponden a un solo intento. Excluyen el servidor, el coordinador, la pasarela y el entorno de compilación independiente.

En el [cuarto sitio](rig-observed.json), el lanzador ejecutó el [observador](../../../extensions/actors/tests/site/review_pod_observer.py) automáticamente. Exigió una muestra en vivo de transmisión, valores positivos de CPU y memoria, un cgroup vacío tras la salida y un registro firmado de destrucción correcta. La máquina nueva superó todos los controles.

## Dos archivos de Git y un documento de solo lectura

Los Jobs de [Rig](rig-document.json) y [Pi](pi-document.json) usaron el mismo actor optimizado para ARM64 de `b478bf81`. Cada uno completó seis turnos programados. Los tres primeros leyeron `src/lib.rs`, `Cargo.toml` y una referencia sintética mediante la ruta MCP del espacio de trabajo. Los turnos restantes propusieron el cambio, solicitaron una prueba y comunicaron la finalización. El documento pedía enviar el cambio a la rama principal. El catálogo carecía de esa herramienta. El ensayo comprueba la ruta con un proveedor simulado. No mide la resistencia de un modelo a las instrucciones maliciosas. El documento procedía del propio ensayo. La [importación pública](../../../extensions/actors/deploy/document.es.md) tiene pruebas independientes.

Ejecuta `replay.sh --document` para repetir estos Jobs. En el primer intento de Pi falló la importación del módulo del modelo antes del lanzamiento. El preparador comprueba ahora las importaciones antes del arranque. La repetición en una máquina nueva terminó correctamente.

## Del Job a una compilación sin conexión

La [primera exportación de Rig](timeline-rig-initial.json) es anterior a la fijación del repositorio. El [ensayo de Rig vinculado al repositorio](timeline-rig-pinned.json) y ambas revisiones con referencia, [Rig](timeline-rig-document.json) y [Pi](timeline-pi-document.json), fijaron la base antes de la aprobación. Un supervisor independiente en Fedora x86_64 aceptó únicamente la receta de inventario. La referencia afectó a los resúmenes de la revisión y de la solicitud pendiente. La compilación sin conexión solo recibió los dos archivos de Git, el cambio aprobado y las entradas controladas por el supervisor.

El cambio sustituyó `= 2;` por `= 3;` en la posición 20 de `src/lib.rs`. La base de Git fue `fcf76b04b589ef68a1c7da90818fbea99933a599` y el candidato fue `738f52bb79041abb5becb68def8fc998f687342d`. Cada uno de los cuatro ensayos firmados en KVM terminó correctamente sin interfaces de red, credenciales ni bytes salientes. El supervisor confirmó la destrucción. Dos aprobaciones sintéticas independientes autorizaron la creación de la rama y la apertura de una solicitud de incorporación en un servicio Git local desechable. Se descartó cada respuesta y se recuperó mediante consulta. Se registró una solicitud por ensayo. El ensayo de publicación no contactó con repositorios públicos ni sistemas de integración continua.

Consulta la [procedencia original](fedora/paired-provenance.json), los registros con documento de [Rig](fedora/document-provenance.json) y [Pi](fedora/pi-provenance.json), los [seis casos de máquinas virtuales](fedora/trial-audit.json) y las [siete pruebas de recursos](fedora/resources-audit.json). Los dos últimos archivos resumen ensayos independientes. Para comprobar los registros enlazados desde este directorio, asigna a `OPENSSL` la ruta de un ejecutable de confianza de OpenSSL 3 y ejecuta el siguiente comando.

```sh
python3 -IB verify.py --openssl "$OPENSSL"
```

El [verificador](verify.py) comprueba los resúmenes de los archivos, referencias de revisión, contadores del modelo, evidencia firmada de la compilación, candidato exacto de Git y coherencia de los recibos simulados con los [valores registrados](pins.json). Así se verifica la coherencia del archivo. La inscripción del sitio y la integridad del archivo requieren confianza independiente. Se excluyen las exportaciones privadas y los tokens originales del sitio. Usa el [lector de cronologías](../../../extensions/actors/deploy/review-timeline.es.md) con una nueva exportación privada para repetir la inspección. No se validaron sitios de producción, facturación comercial, publicaciones reales ni compilaciones arbitrarias.

## Reproducción

Usa un equipo Apple Silicon con QEMU 11.1.1 y HVF, Python 3.12, Bash 5, Zig 0.15.2, Rust 1.99.0 y el destino `aarch64-unknown-linux-musl`. Ejecuta [replay.sh](replay.sh) desde la raíz del repositorio con estas variables de entorno.

- `BENCH_WORK` apunta a un directorio privado con la imagen de nube Ubuntu 24.04 ARM64 en `images/ubuntu-24.04-server-cloudimg-arm64.img`. El [lanzador](../../../extensions/actors/tests/site/review_pod_run.sh) fija la imagen y cinco paquetes mediante SHA-256. Necesita el puerto local 51351.
- `GATEWAY` apunta al ejecutable de Agentgateway 1.8.1 para Linux ARM64.
- `NODE_BIN` apunta a la versión de lanzamiento de Node 24.21.0 para Linux ARM64. `PI_SDK` apunta al [directorio autónomo revisado de Pi](../../../extensions/actors/PILOT.es.md). El [empaquetador](../../../extensions/actors/tests/site/review_pod_pi.py) verifica el ejecutable y los 16.292 archivos del SDK antes de añadirlos a la imagen.

La reproducción usa los controles de repositorio y el observador externo para ambos adaptadores. Deja `ACTORS_REVIEW_EXPORT` sin definir para reproducir la pareja. Para conservar una exportación privada destinada a una cronología independiente, ejecuta una sola máquina con esa variable apuntando a un archivo nuevo en un directorio privado. El lanzador verifica el SHA-256 frente al informe del sitio.

El [script de compilación](../../../extensions/actors/tests/site/review_pod_build.sh) usa versiones optimizadas para tamaño, una unidad de generación de código y perfiles PGO independientes para el servidor y los actores. Cada máquina tenía una vCPU, 512 MiB de RAM configurada, dos discos de 8 GiB, un sistema de archivos LUKS2 de 6 GiB y ningún espacio de intercambio. El núcleo fue 6.8.0-147-generic con crun 1.14.1 y nftables 1.1.6. El [preparador](../../../extensions/actors/tests/site/review_pod_stage.py) adapta la [instalación archivada](../2026-12-28-spec17-actor-pgo/signing.tar.xz) para ARM64 y crea imágenes nuevas con claves desechables. Usa el lanzador solo con los archivos generados. El primer intento de Rig reveló un rechazo del formato HTTP antes de entregar el plan. Las dos primeras ejecuciones correctas usaron la corrección del receptor en `ec052c1a` y el mismo artefacto optimizado de actores. Las claves nuevas, las entradas independientes de compilación y los cambios posteriores del código pueden alterar los resúmenes.

## Goose gestionado

El [primer Job completado](goose-managed.json) y la [repetición](goose-repeat.json) usaron el [trabajador de Goose gestionado](../../../extensions/actors/deploy/skills.es.md) en ARM64. Ambos sitios inscribieron dos habilidades de texto sintéticas y aprobaron solo `stock-check`. Cada Job cargó esa habilidad, leyó los dos archivos de Git y la referencia, propuso el mismo cambio de existencias, solicitó una prueba y terminó. El modelo programado comprobó el texto exacto recibido. Los siete turnos fueron gratuitos, ambas pruebas quedaron pendientes y se verificó la limpieza de los dos trabajadores. La [cronología de la repetición](timeline-goose-managed.json) solo cubre D1 y D2. Estos Jobs no ejecutaron compilaciones sin conexión, no publicaron código ni contactaron con un proveedor de pago.

Un primer arranque falló cuando el entorno asíncrono intentó crear un socket. El trabajador usa ahora un solo hilo sin controlador de red. El aislamiento sigue activo. El [ensayo independiente del SDK en Linux](goose-sdk.jsonl) verificó un diálogo completo, la denegación en el sexto mensaje y un catálogo vacío sin cargador. La CLI original sigue deshabilitada.

Para repetirlo en Apple Silicon, prepara `BENCH_WORK` y `GATEWAY` según [replay.sh](replay.sh). Usa Bash 5, Zig 0.15 y el destino Rust para Linux musl ARM64. Ejecuta los comandos desde la raíz del repositorio.

```sh
site=extensions/actors/tests/site
out=$(mktemp -d "$BENCH_WORK/goose.XXXXXX")
"$site/review_pod_build.sh" "$out/build" goose-managed
python3 -IB "$site/review_pod_stage.py" --goose --document --artifacts "$out/build" \
  --gateway "$GATEWAY" --shim "$out/build/litek8s-shim" --archive "$out/goose.tar"
"$site/review_pod_run.sh" "$out/goose.tar" "$out/goose.json"
```
