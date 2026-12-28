# Prueba del transporte del ejecutor

[English](README.md) · [Datos de Darwin arm64](darwin-arm64.json) · [Especificación 17a](../../../../docs/es/specs/17a-actor-implementation.md)

Se mantiene kube-rs en el ejecutor. El ejemplo independiente de Hyper produjo un ejecutable más pequeño, pero abrió una conexión TLS por llamada. La prueba no mide el ahorro incremental en el binario de los actores ni demuestra equivalencia en autenticación, admisión, revocación y limpieza.

## Reproducción

Usa la revisión `1dd1177e` con Rust 1.99.0, Python 3.9 o posterior con soporte de TLS 1.3 y la herramienta de línea de comandos de OpenSSL. Ejecuta estos comandos desde la raíz del repositorio.

```sh
dev/cargo build --locked --release --manifest-path extensions/actors/Cargo.toml \
  --example runner-kube --example runner-hyper
target=$(dev/cargo --print-target)
python3 -IB extensions/actors/trials/runner-client/run.py \
  "extensions/actors/target/${target:+$target/}release/examples" --idle-seconds 60
dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --lib runner::
```

Si Cargo usa otro directorio de destino, sustituye `extensions/actors/target` por su ruta. El [servidor de prueba](run.py) crea una autoridad de certificación temporal y escucha por HTTP/1.1 en la interfaz de bucle local IPv4. Los dos ejemplos usan la misma autoridad fijada y la misma credencial sintética. No hacen falta kubeconfig, un servidor de Kubernetes, credenciales del usuario ni una sesión MCP. La prueba falla si falta una solicitud, cambia el cuerpo o el ámbito, se repite una llamada inesperada, se usa un binario de depuración o queda incompleto el muestreo.

## Qué se mide

El [ejemplo de kube-rs](../../examples/runner-kube.rs) activa las funciones de cliente del manifiesto de los actores, reutiliza conexiones y envía solicitudes directas sin reintentos automáticos, como el [ejecutor](../../src/runner/client.rs). El [ejemplo de Hyper](../../examples/runner-hyper.rs) reproduce de forma independiente la conexión TLS verificada y la negociación HTTP/1.1 por solicitud del [cliente de la interfaz](../../../../src/ui/client.rs). Ninguno enlaza módulos privados del núcleo. Ambos ejecutan la [misma secuencia](../../examples/client_trial/mod.rs) con límites de tres segundos por llamada y 4 MiB por respuesta.

Cada ensayo normal inicia un proceso cliente. Se mide desde el POST del Job suspendido hasta una observación Ready coincidente. Las siete llamadas incluyen la creación de la cuenta, ambas lecturas de registro, el parche condicional de activación, la lista de Pods por nombre exacto y la lectura del Pod. Las cinco llamadas de cancelación vuelven a comprobar la propiedad, eliminan con condiciones de UID y versión del recurso y verifican la ausencia del Job. Se modela el [flujo del Job](../../../../src/agent_runs/live.rs) con un control de registro local. No se ejecutan cargas. El envío real requiere [pruebas independientes del ejecutor](../../src/runner/reconcile.rs). En producción se usan observaciones de Pods aprobadas por el verificador. El listado con selector de campo solo comprueba el transporte.

El servidor conserva el Job suspendido antes de interrumpir la respuesta al POST. Otro proceso lo recupera por nombre, repite una vez el listado restringido tras un HTTP 410 y descarta una observación retrasada. Los dos procesos realizan 17 llamadas en total, incluidas comprobaciones independientes de acceso denegado y respuesta demasiado grande. La sustitución del Job detiene el ensayo antes de la activación. Cambiar la cuenta tras alcanzar Ready impide ambas eliminaciones. Las [pruebas del ejecutor](../../src/runner/tests.rs) comprueban por separado las decisiones reales de registro, cancelación, reinicio y limpieza.

## Observaciones locales

El [registro](darwin-arm64.json) corresponde a compilaciones optimizadas con LTO ligero en Apple silicon. La tabla muestra la mediana de tres ensayos normales. Se tomaron 61 muestras a intervalos de un segundo del tercer cliente tras la cancelación, sin incluir el servidor Python. Darwin informa de RSS y tiempo de CPU mediante `ps`. Linux mide PSS y RSS mediante `smaps_rollup` y los ciclos de contabilidad de CPU mediante procfs. Una diferencia nula indica que el contador no avanzó de forma medible. La PSS no está disponible en Darwin.

| Cliente | Bytes del ejecutable | Solicitudes | Conexiones TLS | Ready (ms) | Mediana de RSS en reposo (KiB) |
| --- | ---: | ---: | ---: | ---: | ---: |
| kube-rs | 9 095 280 | 12 | 1 | 24,301 | 9968 |
| Hyper | 4 315 152 | 12 | 12 | 25,817 | 8832 |

Estas observaciones breves incluyen la latencia del servidor de prueba y la actividad del equipo. Quedan fuera la planificación, las descargas de imágenes, las llamadas al proveedor, el coste en reposo del sitio completo y su capacidad de procesamiento.
