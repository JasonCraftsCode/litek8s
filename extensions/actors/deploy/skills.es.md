# Aprobar una habilidad de Goose para una revisión

[English](skills.md) · [Imagen del trabajador](worker.es.md) · [Revisión conectada](review.es.md)

Una habilidad es una instrucción breve que el modelo puede solicitar por nombre. El operador del sitio aporta el texto. El solicitante elige los nombres y un revisor independiente aprueba el contenido exacto mediante su resumen. El coordinador entrega el texto por la ruta MCP del espacio de trabajo. Cargar una habilidad no concede herramientas, acceso a archivos ni permisos de ejecución adicionales.

## Compilar el trabajador

`goose-managed@1` ejecuta el [bucle de agente de Goose 1.64.0](../src/harness/goose/Cargo.toml) con el coordinador como único proveedor de herramientas. La CLI original (`goose@1`) sigue anunciando su cargador local con el catálogo vacío y permanece deshabilitada. El trabajador gestionado carece de directorios locales de habilidades, scripts, extensiones y credenciales del modelo.

Prepara `$GOOSE_CONTEXT` con los tres [archivos comunes](worker.es.md). Escribe `{"bridge":"10.42.0.1:9443","harness":"goose-managed@1"}` en `worker.json` con la dirección del puente inscrito. Desde la raíz del repositorio, en un sistema Linux de la arquitectura del nodo, verifica el ejecutable de lanzamiento con la compilación aprobada antes de crear la imagen.

```sh
manifest=extensions/actors/src/harness/goose/Cargo.toml
target=$(dev/cargo --print-target)
dev/cargo build --locked --release --manifest-path "$manifest"
worker="${CARGO_TARGET_DIR:-extensions/actors/src/harness/goose/target}/$target/release/actors-goose-worker"
sha256sum "$worker"
install -m 0555 "$worker" "$GOOSE_CONTEXT/actors-goose-worker"
docker build -f extensions/actors/deploy/worker.Dockerfile --target goose-managed -t worker-goose "$GOOSE_CONTEXT"
```

## Inscribir dos habilidades y solicitar una

Fija el resumen de la imagen en `placement.image` antes de generar `review-site.json` durante la [inscripción](review.es.md). Desde `extensions/actors`, ajusta el sitio antes de instalarlo. Las habilidades se mantienen aparte de `snapshot.files`. Usa solo texto sin datos sensibles. El ConfigMap del coordinador contiene toda la colección del sitio.

```sh
jq '.review.harness = "goose-managed@1"
  | .review.tools += ["load_skill"]
  | .review.snapshot.skills = {
      "stock-check":"Check the approved stock constant before requesting the test.",
      "other-review":"This text is outside the selected skill set."
    }' review-site.json > goose-site.json
python3 -IB deploy/render.py trusted-http goose-site.json > goose-install.json
```

Instala `goose-install.json` con el [procedimiento del sitio de confianza](README.es.md). Los nombres deben cumplir `[a-z][a-z0-9-]{0,47}`. Puedes inscribir hasta ocho textos que incluyan algún carácter distinto de un espacio en blanco. Cada cadena JSON en UTF-8 admite hasta 2048 bytes incluidas las comillas. Los únicos caracteres de control admitidos son tabulaciones y finales de línea. Para omitir las habilidades, excluye tanto `load_skill` como el mapa de habilidades.

Prepara `draft.json` según el [ejemplo de revisión](review.es.md). Solicita `load_skill` como herramienta obligatoria. Incluye solo los nombres necesarios para esta ejecución.

```sh
jq --argjson deadline "$(( $(date +%s) + 270 ))" '
  .requestKey = "goose-review-1" | .deadline = $deadline
  | .harness = "goose-managed@1" | .tools += ["load_skill"]
  | .skills = ["stock-check"] | .input = ("Load stock-check. " + .input)
' draft.json > goose-draft.json
```

Envía `goose-draft.json` a `POST /v1alpha1/access/preview` o `access_preview`. Verifica que el esquema solo enumere `stock-check`. Compara `intent.skills` con el SHA-256 de cada cadena JSON canónica aprobada, incluidas las comillas y sin salto de línea final. Comprueba también `intent.snapshotDigest`. Envía el mismo cuerpo a `POST /v1alpha1/runs` y sigue la [aprobación independiente](review.es.md). Cambiar una habilidad exige una nueva aprobación. Para ocultar el cargador incluso en un sitio con habilidades, omite `load_skill` en `tools` y la lista `skills` de la solicitud.

El modelo puede solicitar `{"name":"load_skill","arguments":{"name":"stock-check"}}`. El coordinador verifica la llamada pendiente y el contenido aprobado antes de devolver el texto. Rechaza nombres desconocidos, parámetros adicionales y rutas. Trata los resultados como datos no confiables. La conversación privada y la [exportación](review-export.es.md) pueden contener el texto seleccionado. Las habilidades quedan fuera del árbol Git y de la compilación sin conexión. Consulta las [pruebas ARM64](../../../bench/results/2026-12-28-spec17-connected/README.es.md#goose-gestionado).
