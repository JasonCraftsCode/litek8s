# Inspeccionar una revisión conectada y solicitar una prueba sin conexión

[English](review-export.md) · [Piloto de desarrollo](../PILOT.es.md)

Guarda en `REVIEW` la respuesta privada de `GET /v1alpha1/runs/{id}` que recibe el solicitante tras completarse la tarea. Usa un directorio privado y `umask 077`. El archivo contiene código fuente. Exclúyelo de los registros, los artefactos de publicación y la imagen del trabajador. Compara la respuesta con la intención aprobada y revisa los cambios. Guarda en `REVIEW_PIN` el SHA-256 de los **bytes exactos de la respuesta**. La exportación admite hasta 64 KiB.

## Inspección sin ejecutar código

Usa la ruta y el resumen del Git de confianza de la [prueba del repositorio](../PILOT.es.md#probar-las-operaciones-de-repositorio). Ejecuta el comando desde la raíz del repositorio.

```sh
dev/cargo run --release --locked --manifest-path extensions/actors/Cargo.toml -- \
  repository-stage --git "$git_executable" --git-sha256 "$git_pin" \
  --review "$REVIEW" --review-sha256 "$REVIEW_PIN"
```

El conector comprueba la intención, la ejecución, el intento, la generación, la instantánea de dos archivos y el catálogo filtrado. Reconstruye la referencia exacta del cambio y cualquier solicitud de prueba pendiente con las mismas reglas del espacio de trabajo. Comprueba los archivos originales en Git, crea un commit sin referencia y verifica que la referencia base siga intacta. El resultado incluye la posición en bytes, el texto anterior y nuevo, los resúmenes de los archivos y los identificadores de los commits. Al terminar se elimina el repositorio desechable.

Trata la respuesta como datos sin verificar. Su resumen identifica una copia concreta. El conector no puede autenticar un archivo guardado como decisión vigente del coordinador. La inspección no hereda derechos ni inicia pruebas ni autoriza la publicación.

## Combinar con la receta fija de Rust sin conexión

Esta prueba solo admite las [entradas sintéticas de inventario](../src/pilot/repository/stock.json). Usa `source` como `src/lib.rs` y `manifest` como `Cargo.toml`, conservando todos los saltos de línea. Permite editar únicamente `src/lib.rs`. El cambio exacto sustituye `= 2;` por `= 3;`. La solicitud pendiente debe especificar `rust-test@3`. El supervisor aporta por separado el archivo de bloqueo y las dependencias. Este perfil de compilación excluye los demás proyectos.

Sigue las [instrucciones de KVM en x86_64](../PILOT.es.md#ejecutar-las-pruebas-desechables-de-kvm-en-x86_64). Incluye la exportación en **ambas** invocaciones de la prueba combinada.

```bash
paired+=(--review "$REVIEW")
python3 -B "$kvm/repository.py" "${assets[@]}" "${paired[@]}"
```

Compara `manifest.reviewSha256` con `REVIEW_PIN` y revisa todo el manifiesto nuevo antes de asignar `PAIRED_PIN`. A continuación ejecuta el comando aprobado de la prueba combinada y el auditor del piloto. Cada cambio en la exportación exige revisar el manifiesto de nuevo. El conector vincula su resumen con la concesión del nuevo repositorio desechable y con el desafío del firmante del código fuente. Solo las entradas sintéticas verificadas previamente pueden llegar a la máquina virtual. El informe firmado de la máquina condiciona dos decisiones de revisión simuladas por separado en la plataforma local de prueba. No se autoriza ninguna rama, solicitud de cambios ni tarea de integración continua real.
