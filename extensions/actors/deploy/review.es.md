# Ejecutar una revisión conectada en un Job de confianza

[English](review.md) · [Despliegue del sitio](README.es.md) · [Imágenes de trabajo](worker.es.md) · [Traspaso sin conexión](review-export.es.md)

Usa un sitio desechable `shop-8` ya inscrito. Este perfil ejecuta una versión fijada del SDK de Rig o Pi con un modelo privado y gratuito. El coordinador mantiene la conversación, comprueba las llamadas a herramientas y custodia la credencial del modelo. Agentgateway autentica cada solicitud. El trabajador carece de token de la API del clúster, credencial del modelo, copia del repositorio, terminal y permiso para ejecutar pruebas. Se requieren los controles del host y el verificador independiente.

## Inscribir la imagen y la ruta

Drena las tareas antes de cambiar el destino. Crea la [imagen del adaptador](worker.es.md), fija su resumen en `placement.image` e instala la CA de la pasarela. Añade `review` a la configuración del sitio que usa [render.py](render.py) para `trusted-http`. Esto selecciona un trabajador dedicado a revisiones en lugar del de inventario. Usa otro sitio para ejecutar Jobs de inventario en paralelo. Se sigue necesitando el servicio de inventario y sus identidades independientes de entrega y conciliación.

Asigna a `git_executable` y `git_pin` la [ruta absoluta y el SHA-256 aprobados para Git](../PILOT.es.md#probar-las-operaciones-de-repositorio). El conector crea un repositorio desnudo desechable, lee los dos archivos permitidos y comprueba el commit base. El siguiente comando prepara los dos archivos sintéticos públicos de la receta de inventario sin conexión. Ejecútalo en `extensions/actors` tras preparar el archivo de sitio normal con la inscripción real del puente y el resumen del trabajador.

```sh
umask 077
target/release/litek8s-actors repository-snapshot --git "$git_executable" --git-sha256 "$git_pin" > stock-base.json
jq --slurpfile stock stock-base.json '
  .review = {harness:"rig@1", image:.placement.image,
    owner:"user/mira", requester:"user/ana", modelAddress:"10.42.0.1:19447",
    tools:["read_file","propose_patch","request_test"],
    repository:$stock[0].repository, snapshot:$stock[0].snapshot}
' site.json > review-site.json
python3 -IB deploy/render.py trusted-http review-site.json > review-install.json
```

Genera e instala los recursos mediante el [procedimiento del sitio de confianza](README.es.md). Usa solo texto desechable sin datos confidenciales. La instantánea está en el ConfigMap del coordinador y el diario privado contiene entradas, salidas y la conversación con las herramientas. Cada archivo debe ocupar como máximo 4 KiB en JSON. Solo se puede editar una ruta. En otra instantánea, el archivo de solo lectura puede proceder de una [importación de documentación aprobada por separado](document.es.md). Omite el campo `repository` de inventario en esa revisión independiente. Esa instantánea no es apta para la compilación de inventario.

Instala `model-ca.pem` y `model-client.pem` (certificado de cliente seguido de la clave privada) en el Secret TLS del coordinador. Solo el coordinador obtiene una ruta TCP al puerto y la IPv4 privada seleccionados. Usa un origen y una identidad distintos para el modelo. El certificado del servidor debe cubrir la IP. El [modelo de prueba](../tests/site/review_model.py) implementa el perfil fijo sin flujo continuo de `POST /v1/chat/completions`. Debe imponer un coste cero y límites de 32 768 tokens de entrada y 2048 de salida por turno. El coordinador permite ocho turnos, verifica el uso y conserva la reserva ante una respuesta incierta. Quedan deshabilitados los servicios de pago, los reintentos automáticos y las herramientas alojadas por el proveedor.

## Previsualizar y autorizar

Inscribe y acepta los tres actores del sitio. Con la identidad solicitante inscrita, envía el cuerpo siguiente a `POST /v1alpha1/access/preview` o a la herramienta MCP de gestión `access_preview`. Genera un plazo de hasta 300 segundos. Envía el mismo cuerpo a `POST /v1alpha1/runs`. Solo esta última solicitud guarda la petición de ejecución.

```sh
jq -n --argjson deadline "$(( $(date +%s) + 270 ))" '{
  "requestKey": "review-1", "actor": "agent/support", "actorVersion": 1,
  "profile": "review", "harness": "rig@1", "deadline": $deadline,
  "input": "Read src/lib.rs, propose changing STOCK to 3 and request a reviewed test.",
  "tools": ["read_file", "propose_patch", "request_test"], "optionalTools": []
}' > draft.json
```

Si omites el adaptador, se usa la revisión inscrita. Comprueba el repositorio, el commit base, el pagador, el alcance de la prueba, la imagen, los esquemas, las opciones omitidas, el resumen de la instantánea, el destino del modelo, la persona responsable, el límite de coste cero y el plazo. Una capacidad obligatoria ausente impide el inicio. Un revisor independiente consulta `GET /v1alpha1/requests/{runId}` y envía la revisión y el resumen exactos con `decision` igual a `approve` o `refuse` a `/v1alpha1/requests/{runId}/decisions`. Cada voto debe proceder de una persona distinta con permiso. Un cambio de adaptador requiere otra aprobación y un Job nuevo.

El Pod utiliza la ruta existente `/v1alpha1/operations`. El coordinador solo entrega el plan si la evidencia reciente del host coincide con la asignación y el Pod. Verifica el descubrimiento, los alias nativos, los parámetros y la llamada pendiente del modelo. Repetir una secuencia idéntica devuelve la respuesta anterior. Un conflicto pone el intento en cuarentena. Usa `POST /v1alpha1/runs/{runId}/cancel` con `{"revision":1}` para revocar el acceso e iniciar la limpieza.

Como solicitante, consulta `GET /v1alpha1/runs/{runId}`. La aprobación, el resultado del trabajador, el uso del proveedor, las reservas sin resolver y la limpieza observada de forma independiente tienen campos distintos. Espera a que `assignment.phase` sea `cleaned` y `assignment.outcome` sea `succeeded`. En el caso de inventario, la prueba solicita las dependencias empaquetadas y el destino Rust x86_64 musl en una máquina virtual nueva sin red. Esta solicitud no concede permisos de ejecución. [Inspecciona y fija la exportación](review-export.es.md) para una compilación desechable separada. El resultado del trabajador no autoriza ninguna publicación externa.
