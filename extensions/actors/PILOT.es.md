# Pruebas desechables de desarrollo y del agente nativo

[English](PILOT.md) · [Extensión de actores](README.es.md) · [Requisitos D1–D4](../../docs/es/specs/17a-actor-implementation.md) · [Casos del adaptador](contract/17-harness-cases.json)

Estas dos pruebas opcionales cubren límites distintos. La de Git controla todo el repositorio y la plataforma de revisión. La de Pi usa el SDK instalado, un espacio de trabajo fijo e inferencia simulada. Ningún comando acepta un repositorio de usuario, instrucciones de proyecto, credenciales ni la dirección de un proveedor real. Ambos se ejecutan desde la raíz del repositorio.

## Probar las operaciones de repositorio

Usa Git 2.29 o posterior de una fuente de confianza, con sus comandos internos y un directorio temporal privado en un sistema de archivos que permita ejecutar binarios. El resumen del ejecutable debe coincidir con la instalación aprobada. El siguiente comando mide el binario local para una prueba desechable. Si la instalación tiene una revisión independiente, compara primero la medición con el resumen aprobado.

```sh
git_executable=$(command -v git)
git_pin=$(shasum -a 256 "$git_executable" | cut -d' ' -f1)
dev/cargo run --locked --manifest-path extensions/actors/Cargo.toml -- \
  repository-trial --git "$git_executable" --git-sha256 "$git_pin"
dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --lib pilot::repository
```

Las pruebas requieren Git en un directorio absoluto de PATH. En Linux también se puede usar `sha256sum` en lugar de `shasum -a 256`.

| Etapa | Qué comprueba el comando |
| --- | --- |
| D1 | El conector copia el ejecutable verificado y crea un repositorio privado sin árbol de trabajo con tres archivos normales. El espacio de trabajo aprobado contiene dos archivos. Git se ejecuta sin heredar el entorno y sin protocolos de red ni ganchos. |
| D2 | Una edición inequívoca de `src/lib.rs` crea un commit sin referencia. El resultado incluye el texto anterior y nuevo, la posición en bytes, los resúmenes SHA-256 y los identificadores de los commits. El conector reconstruye el cambio antes de cada escritura. |
| D3 | El verificador comprueba los bytes de las dependencias, la firma del anfitrión, la asignación y el destinatario exactos, la vigencia, la cancelación, los límites de recursos y la destrucción. El comando usa datos de prueba y un supervisor simulado efímero. Nunca ejecuta la receta de pruebas. |
| D4 | Un revisor simulado firma por separado la creación de la rama y la apertura de la solicitud de cambios. SQLite registra cada aprobación de un solo uso antes del envío. Un canal privado autenticado comunica al cliente con la plataforma de revisión de prueba. Git comprueba las referencias y registra cada efecto y su recibo de forma atómica. La prueba descarta ambas respuestas y consulta los recibos por separado en modo de solo lectura. |

El resultado debe incluir `publication.pullRequests = 1`, dos operaciones distintas con `response = lost`, `livePublication = false` y `projectCodeExecuted = false`. Si falta un recibo se mantienen el registro del envío y la reserva del gasto. El comando destruye el repositorio, la plataforma y el diario temporales al terminar normalmente. El diario sobrevive a la pérdida de conexión durante la prueba. Quedan fuera del conector la recuperación tras reinicios en producción, las solicitudes de cambios externas, la integración continua, las fusiones y los despliegues.

## Probar Pi nativo en macOS

Usa un binario de confianza de Node 24 y una instalación autónoma de `@earendil-works/pi-coding-agent` 1.12.0 con sus dependencias. Asigna a `NODE_BIN` la ruta absoluta del ejecutable y a `PI_SDK` el directorio del paquete. El comando siguiente crea un inventario de ambos sin ejecutarlos.

```sh
dev/cargo run --locked --manifest-path extensions/actors/Cargo.toml -- \
  pi-trial --node "$NODE_BIN" --sdk "$PI_SDK"
```

Compara las mediciones `nodeSha256` y `sdkSha256` con la instalación aprobada. Asigna a `NODE_PIN` y `SDK_PIN` los valores hexadecimales verificados. El resumen del SDK incluye la ruta relativa ordenada y el resumen del contenido de cada archivo preparado. El inventario excluye los comandos auxiliares del gestor de paquetes bajo `.bin` y rechaza los demás enlaces simbólicos. Cambiar una dependencia transitiva modifica el resumen.

```sh
dev/cargo run --locked --manifest-path extensions/actors/Cargo.toml -- \
  pi-trial --node "$NODE_BIN" --sdk "$PI_SDK" \
  --node-sha256 "$NODE_PIN" --sdk-sha256 "$SDK_PIN"
dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --lib harness::
```

Cada caso ejecuta el SDK en un proceso nuevo con `sandbox-exec` de macOS y los permisos de Node. La comprobación previa exige que se deniegue la escucha local, que no se puedan crear procesos ni hilos de trabajo, que se bloqueen los complementos nativos y que se restrinja el acceso a archivos. El controlador fija un plazo de 15 segundos, limita cada mensaje entrante a 64 KiB y la salida total del proceso a 256 KiB. El SDK usa una sesión en memoria y un cargador de recursos explícito. El controlador Rust inspecciona los esquemas de herramientas serializados por el proveedor mediante canales privados de entrada y salida antes de entregar cada respuesta simulada en flujo. No se inicia ningún servicio de red. El cambio de catálogo se comprueba solo en el registro.

## Evidencia y requisitos pendientes

En Apple arm64 con macOS 27.3.1, Git 2.54.0 superó nueve pruebas del repositorio. La interfaz de línea de comandos recuperó las dos respuestas perdidas y abrió una revisión local. Node 24.21.0 y Pi 1.12.0 superaron siete casos del SDK y el del registro. La revisión admitió cuatro llamadas al modelo, un parche y una solicitud pendiente, sin iniciar pruebas. El catálogo vacío no expuso herramientas. La falta de herramientas y la ampliación del esquema impidieron todas las llamadas al modelo. La revocación y la cancelación detuvieron la ejecución tras una única admisión en cada caso. El comando confirmó la limpieza.

La comprobación de aislamiento cubre únicamente esta prueba local. El sitio aún requiere verificación independiente del ejecutor, una imagen y un perfil de aislamiento cualificados, una máquina virtual dedicada sin conexión para código arbitrario, observaciones de confianza del anfitrión, autorización real del propietario y del revisor, y un conector de publicación inscrito por separado. Estos resultados no establecen aptitud para producción ni comparaciones de calidad, coste o rendimiento de modelos reales.
