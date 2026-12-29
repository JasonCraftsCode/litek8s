# Inspeccionar una revisión conectada y solicitar una prueba sin conexión

[English](review-export.md) · [Piloto de desarrollo](../PILOT.es.md)

## Fijar el repositorio de inventario antes del inicio

Usa la ruta y el resumen del Git de confianza de la [prueba del repositorio](../PILOT.es.md#probar-las-operaciones-de-repositorio). Ejecuta los comandos desde la raíz del repositorio. Parte de un sitio con una [configuración de revisión](review.es.md) existente.

```sh
umask 077
dev/cargo run --release --locked --manifest-path extensions/actors/Cargo.toml -- \
  repository-snapshot --git "$git_executable" --git-sha256 "$git_pin" > stock.json
jq --slurpfile stock stock.json '.review += $stock[0]' site.json > site-with-stock.json
```

El conector crea un repositorio Git desechable sin árbol de trabajo con los datos fijos del ejemplo de inventario. Solo lee `src/lib.rs` y `Cargo.toml` mediante el adaptador de Git. Comprueba el commit base y el resumen de la instantánea antes de devolver `repository` y `snapshot`. El archivo de bloqueo y el archivo privado del ejemplo quedan fuera de la instantánea del trabajador. Solo se puede editar `src/lib.rs`. El comando no admite copias de trabajo, repositorios remotos ni referencias del usuario.

Genera la configuración del sitio y comprueba que la vista previa de inicio fije `example/stock`, la base `fcf76b04b589ef68a1c7da90818fbea99933a599` y el mismo valor de `repository.snapshotDigest` que `stock.json`. Al añadir un [documento aprobado](document.es.md) cambian el `snapshotDigest` completo y el catálogo de lectura. Se conserva el resumen de Git. Antes de aprobar la ejecución revisa el destino del modelo, el pagador, el presupuesto, las rutas de las herramientas y la aprobación independiente de pruebas.

## Inspección sin ejecutar código

Guarda en `REVIEW` la respuesta privada de `GET /v1alpha1/runs/{id}` que recibe el solicitante tras completarse la tarea. Usa un directorio privado y `umask 077`. El archivo contiene código fuente. Exclúyelo de los registros, los artefactos de publicación y la imagen del trabajador. Compara la respuesta con la intención aprobada y revisa los cambios. Guarda en `REVIEW_PIN` el SHA-256 de los **bytes exactos de la respuesta**. La exportación admite hasta 64 KiB.

```sh
dev/cargo run --release --locked --manifest-path extensions/actors/Cargo.toml -- \
  repository-stage --git "$git_executable" --git-sha256 "$git_pin" \
  --review "$REVIEW" --review-sha256 "$REVIEW_PIN"
```

El conector exige una ejecución terminada con éxito y una limpieza verificada sin llamadas al modelo pendientes de resolución. Comprueba la intención, la ejecución, el intento, la generación, la instantánea con la referencia opcional y el catálogo filtrado. Reconstruye la referencia exacta del cambio y cualquier solicitud de prueba pendiente con las mismas reglas del espacio de trabajo. Comprueba los archivos originales en Git, crea un commit sin referencia y verifica que la referencia base siga intacta. El resultado incluye la posición en bytes, el texto anterior y nuevo, los resúmenes de los archivos y los identificadores de los commits. Al terminar se elimina el repositorio desechable.

Si la exportación identifica un repositorio, tanto la inspección como la prueba combinada verifican su identificador, el resumen de la instantánea y la base reconstruida en Git. Si hay una prueba pendiente, la receta sin conexión, el destino y las dependencias deben coincidir con lo aprobado. Se pueden inspeccionar exportaciones anteriores sin referencia al repositorio. Solo las entradas exactas del ejemplo de inventario permiten la prueba combinada.

Trata la respuesta como datos sin verificar. Su resumen identifica una copia concreta. El conector no puede autenticar un archivo guardado como decisión vigente del coordinador. La inspección no hereda derechos ni inicia pruebas ni autoriza la publicación.

## Combinar con la receta fija de Rust sin conexión

Esta prueba solo admite las [entradas sintéticas de inventario](../src/pilot/repository/stock.json). Usa `source` como `src/lib.rs` y `manifest` como `Cargo.toml`, conservando todos los saltos de línea. Permite editar únicamente `src/lib.rs`. El cambio exacto sustituye `= 2;` por `= 3;`. La solicitud pendiente debe especificar `rust-test@3`. El supervisor aporta por separado el archivo de bloqueo y las dependencias. Este perfil de compilación excluye los demás proyectos.

Sigue las [instrucciones de KVM en x86_64](../PILOT.es.md#ejecutar-las-pruebas-desechables-de-kvm-en-x86_64). Incluye la exportación en **ambas** invocaciones de la prueba combinada.

```bash
paired+=(--review "$REVIEW")
python3 -B "$kvm/repository.py" "${assets[@]}" "${paired[@]}"
```

Compara `manifest.reviewSha256` con `REVIEW_PIN` y revisa todo el manifiesto nuevo antes de asignar `PAIRED_PIN`. A continuación ejecuta el comando aprobado de la prueba combinada y el auditor del piloto. Cada cambio en la exportación exige revisar el manifiesto de nuevo. El conector vincula su resumen con la concesión del nuevo repositorio desechable y con el desafío del firmante del código fuente. Solo las entradas sintéticas verificadas previamente pueden llegar a la máquina virtual. El informe firmado de la máquina condiciona dos decisiones de revisión simuladas por separado en la plataforma local de prueba. No se autoriza ninguna rama, solicitud de cambios ni tarea de integración continua real.
