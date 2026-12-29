# Pruebas desechables de desarrollo y del agente nativo

[English](PILOT.md) · [Extensión de actores](README.es.md) · [Requisitos D1–D4](../../docs/es/specs/17a-actor-implementation.md) · [Casos del adaptador](contract/17-harness-cases.json)

Estas pruebas opcionales cubren límites distintos. La de Git controla todo el repositorio y la plataforma de revisión. La de Pi usa el SDK instalado, un espacio de trabajo fijo e inferencia simulada. Ningún comando acepta un repositorio de usuario, instrucciones de proyecto, credenciales ni la dirección de un proveedor real. Ejecuta los comandos desde la raíz del repositorio.

Para ejecutar una tarea aprobada en un Job, consulta la [revisión conectada](deploy/review.es.md). El [traspaso sin conexión](deploy/review-export.es.md) fija la instantánea y el cambio antes de la decisión de prueba independiente.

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

El resultado debe incluir `publication.pullRequests = 1`, dos operaciones distintas con `response = lost`, `livePublication = false` y `projectCodeExecuted = false`. Si falta un recibo se mantienen el registro del envío y la reserva del gasto. El comando destruye el repositorio, la plataforma y el diario temporales al terminar normalmente. Cada consulta usa una sesión de publicación nueva con las mismas identidades del revisor, el supervisor y la plataforma. El conector vuelve a comprobar la firma y la operación exacta antes de usar un recibo guardado. Revocar la revisión bloquea las instantáneas, los cambios y los envíos nuevos. Aún se pueden conciliar los envíos ya registrados. La ausencia del diario impide el acceso. Quedan fuera del conector la recuperación tras reinicios en producción, las solicitudes de cambios externas, la integración continua, las fusiones y los despliegues.

Consulta las [exportaciones de revisiones conectadas](deploy/review-export.es.md) para inspeccionar un cambio propuesto o registrar las entradas exactas del ejemplo de inventario en una prueba combinada con aprobación independiente.

## Ejecutar las pruebas desechables de KVM en x86_64

Usa un anfitrión Linux dedicado como usuario sin privilegios con acceso a KVM. El [preparador](src/environment/kvm/stage.py) necesita una instalación de confianza de Rust 1.99 para GNU con el destino x86_64 musl, rust-lld, GNU ldd, Python 3, OpenSSL 3 y QEMU con KVM y seccomp. El anfitrión debe permitir ejecutar programas en un directorio temporal privado. Las tres primeras baterías comprueban el controlador y el conector Git real con firmantes simulados, sin arrancar ninguna máquina virtual. La última espera rechazos explícitos de un desafío obsoleto y una medición alterada.

```bash
kvm=extensions/actors/src/environment/kvm
dev/cargo build --release --locked --manifest-path extensions/actors/Cargo.toml --bin litek8s-actors
export ACTORS_BIN="${CARGO_TARGET_DIR:-$PWD/extensions/actors/target}/release/litek8s-actors"
python3 -B "$kvm/test_trial.py"
python3 -B "$kvm/test_resources.py"
python3 -B "$kvm/test_repository.py"
```

Asigna a `KERNEL` un núcleo de Linux x86_64 aprobado con consola serie, initramfs, tmpfs y devtmpfs integrados. El SHA-256 predeterminado es `873e0d21a2ab30d22e60529865381218d927cbf69c7b544eccc23b8dfd0bd279`. Usa `--kernel-sha256` en `assets` solo para un sustituto aprobado por separado. La fase de inventario compila el supervisor fijo de la máquina invitada en el anfitrión. Nunca compila entradas de proyectos. Inspecciona los tres manifiestos antes de arrancar las máquinas.

```bash
assets=(--kernel "$KERNEL" --sysroot "$(rustc --print sysroot)" --qemu "$(command -v qemu-system-x86_64)")
paired=(--actors "$ACTORS_BIN" --git "$(command -v git)")
python3 -B "$kvm/trial.py" "${assets[@]}"
python3 -B "$kvm/resources.py" "${assets[@]}"
python3 -B "$kvm/repository.py" "${assets[@]}" "${paired[@]}"
```

Cada manifiesto cubre ejecutables distintos. Asigna a `RECIPE_PIN`, `PROBES_PIN` y `PAIRED_PIN` los tres valores `sha256` revisados de forma independiente. Un cambio de entrada requiere una revisión nueva. Todas las cargas son ejemplos sintéticos fijos. El comando de QEMU desactiva la red, el monitor, los recursos compartidos del anfitrión y la redirección de puertos. El supervisor controla el inicio mediante un canal serie Unix privado.

```bash
umask 077
records=$(mktemp -d)
python3 -B "$kvm/trial.py" "${assets[@]}" --approved "$RECIPE_PIN" > "$records/recipe.json"
python3 -B "$kvm/resources.py" "${assets[@]}" --approved "$PROBES_PIN" > "$records/probes.json"
python3 -B "$kvm/repository.py" "${assets[@]}" "${paired[@]}" --approved "$PAIRED_PIN" > "$records/paired.json"
```

| Registro | Qué verifica una ejecución satisfactoria |
| --- | --- |
| Receta | Seis arranques independientes prueban un test de Rust satisfactorio y otro fallido, una dependencia ausente, la cancelación y la caducidad abreviada antes de la autorización, y la pérdida del canal tras ella. Un programa separado de preparación de dependencias y la prueba de Cargo sin conexión y con bloqueo se ejecutan en la máquina invitada. |
| Límites | Otra máquina invitada mínima comprueba el límite de 48 procesos, el espacio de direcciones de 2 GiB, el volumen temporal de 128 MiB, los plazos reducidos de CPU y del anfitrión y el descarte de 32 769 bytes de salida. El arranque siguiente comprueba que el volumen temporal está vacío y rechaza la escritura en entradas inmutables. |
| Integración | Un repositorio Git privado suministra el código Rust editado, el manifiesto y el archivo de bloqueo exactos. El firmante del código verifica el candidato y emite una autorización nueva antes del arranque. El conector Rust comprueba el informe original de la máquina y una segunda firma que vincula las mediciones al candidato y la concesión. Dos aprobaciones simuladas y consultas de recibos independientes producen una solicitud de cambios local. |

Los auditores de la receta y de los límites aceptan claves públicas del supervisor. Guarda `sourceKey` y `supervisorKey` de la receta en `SOURCE_KEY` y `RECIPE_KEY`, y `supervisorKey` de los límites en `PROBES_KEY`. Para el registro de integración utiliza sus propios valores de `sourceKey` y `supervisorKey` en `PAIRED_SOURCE_KEY` y `PAIRED_KEY`. La prueba crea claves de firma efímeras fuera de la máquina virtual. Copiar las claves públicas del documento que se comprueba solo demuestra coherencia interna. Un sitio necesita inscripción y custodia independientes.

```bash
python3 -B "$kvm/audit.py" "$records/recipe.json" --approved "$RECIPE_PIN" \
  --source-key "$SOURCE_KEY" --supervisor-key "$RECIPE_KEY"
python3 -B "$kvm/resources.py" --audit "$records/probes.json" --approved "$PROBES_PIN" \
  --supervisor-key "$PROBES_KEY"
python3 -B "$kvm/audit_repository.py" "$records/paired.json" --approved "$PAIRED_PIN" \
  --source-key "$PAIRED_SOURCE_KEY" --supervisor-key "$PAIRED_KEY"
```

El auditor de integración comprueba las firmas del código y del supervisor y el candidato exacto de Git. Verifica la coherencia interna de los dos registros de publicación simulados. Solo la sesión de la plataforma desechable verifica las firmas de los recibos.

Las siete pruebas de límites superaron la auditoría firmada en Fedora 45 x86_64 con KVM. El anfitrión mide el tiempo de CPU de QEMU y la memoria máxima con `wait4`. Los recuentos de almacenamiento temporal y procesos en el informe de la receta son límites superiores conservadores. Los resultados de las comprobaciones de la máquina invitada describen el ejecutable fijo de prueba. El sitio local, el aislamiento de producción, la ejecución de proyectos arbitrarios y la publicación externa siguen sin cualificar. La prueba nunca concede autoridad de publicación a partir de un informe archivado.

## Probar Pi nativo en macOS

Usa un binario de confianza de Node 24 y una instalación autónoma de `@earendil-works/pi-coding-agent` 1.12.0 con sus dependencias. Asigna a `NODE_BIN` la ruta absoluta del ejecutable y a `PI_SDK` el directorio del paquete. El comando siguiente crea un inventario de ambos sin ejecutarlos.

```sh
dev/cargo run --release --locked --manifest-path extensions/actors/Cargo.toml -- \
  pi-trial --node "$NODE_BIN" --sdk "$PI_SDK"
```

Compara las mediciones `nodeSha256` y `sdkSha256` con la instalación aprobada. Asigna a `NODE_PIN` y `SDK_PIN` los valores hexadecimales verificados. El resumen del SDK incluye la ruta relativa ordenada y el resumen del contenido de cada archivo preparado. El inventario excluye los comandos auxiliares del gestor de paquetes bajo `.bin` y rechaza los demás enlaces simbólicos. Cambiar una dependencia transitiva modifica el resumen.

```sh
dev/cargo run --release --locked --manifest-path extensions/actors/Cargo.toml -- \
  pi-trial --node "$NODE_BIN" --sdk "$PI_SDK" \
  --node-sha256 "$NODE_PIN" --sdk-sha256 "$SDK_PIN"
dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --lib harness::
```

Cada caso ejecuta el SDK en un proceso nuevo con `sandbox-exec` de macOS y los permisos de Node. La comprobación previa exige que se deniegue la escucha local, que no se puedan crear procesos ni hilos de trabajo, que se bloqueen los complementos nativos y que se restrinja el acceso a archivos. El controlador fija un plazo de 15 segundos, limita cada mensaje entrante a 64 KiB y la salida total del proceso a 256 KiB. El SDK usa una sesión en memoria y un cargador de recursos explícito. El controlador Rust inspecciona los esquemas de herramientas serializados por el proveedor mediante canales privados de entrada y salida antes de entregar cada respuesta simulada en flujo. No se inicia ningún servicio de red. El cambio de catálogo se comprueba solo en el registro.

## Comprobar Goose antes de admitirlo

Esta comprobación cubre la CLI original (`goose@1`), que sigue deshabilitada. Para una revisión conectada, usa el [trabajador de Goose gestionado](deploy/skills.es.md) (`goose-managed@1`) con las herramientas aprobadas por el coordinador.

En Apple arm64, asigna a `GOOSE_BIN` la ruta absoluta de `Goose.app/Contents/Resources/bin/goose` de la [versión de escritorio 1.64.0](https://github.com/aaif-goose/goose/releases/tag/v1.64.0). El comando verifica el resumen exacto del binario y el equipo de Apple Developer ID `5N2JF58U87`. El archivo tar independiente tiene una firma ad hoc y no supera esta comprobación.

```sh
dev/cargo run --release --locked --manifest-path extensions/actors/Cargo.toml -- \
  goose-trial --goose "$GOOSE_BIN" \
  --goose-sha256 e1680d8719b5ea570a7569a39a2b64db9b747851cca4041938f220b88b0a44a7
```

La comprobación inicia `goose run --no-profile --no-session` en un directorio limpio con el acceso al llavero y la asignación automática de nombres de sesión desactivados. El aislamiento de macOS solo permite el puerto local de prueba. Un token efímero autentica al proceso ante un proveedor simulado privado. El proveedor captura la primera solicitud serializada sin devolver una respuesta del modelo. En el binario probado, el catálogo que debía estar vacío contenía `load_skill`. Por tanto, la [observación registrada](tests/evidence/native-harness.json) indica `unavailable` y cero llamadas admitidas al modelo. El perfil sigue deshabilitado. Nunca elimines una herramienta de una solicitud capturada para superar la comprobación.

Goose 1.64.0 [registra la operación de habilidades por separado de la aprobación](https://github.com/aaif-goose/goose/blob/v1.64.0/crates/goose/src/agents/state_machine_builder.rs#L135-L183). Su [lista de herramientas incluye el cargador incluso sin habilidades](https://github.com/aaif-goose/goose/blob/v1.64.0/crates/oi-kit-agent/src/skills/operation.rs#L285-L295). Exigir aprobación autenticada para ejecutarlo seguiría exponiendo su nombre al modelo. Ninguna configuración admitida que probamos lo eliminó. Antes de activar el perfil hay que superar la prueba completa con un cambio en el proyecto original o una revisión del proceso evaluada por separado.

## Probar el proceso independiente de Rig en macOS

El [manifiesto del proceso](src/harness/rig/Cargo.toml) fija los SDK de Rust `rig-agent` y `rig-core` 0.47.2 con un archivo de bloqueo independiente. Compílalo en un equipo de confianza. La prueba acepta el resumen de un ejecutable revisado y usa el mismo controlador privado y la misma pasarela que Pi.

```sh
rig_dir=$(mktemp -d)
rig_manifest=extensions/actors/src/harness/rig/Cargo.toml
CARGO_TARGET_DIR="$rig_dir" dev/cargo build --release --locked --manifest-path "$rig_manifest"
CARGO_TARGET_DIR="$rig_dir" dev/cargo test --release --locked --manifest-path "$rig_manifest"
worker="$rig_dir/release/actors-rig-worker"
worker_pin=$(shasum -a 256 "$worker" | cut -d' ' -f1)
dev/cargo run --release --locked --manifest-path extensions/actors/Cargo.toml -- \
  rig-trial --worker "$worker" --worker-sha256 "$worker_pin"
```

El proceso recorre los estados de Rig `CallModel`, `CallTools` y `Done` con un máximo de ocho turnos. El controlador comprueba las definiciones de herramientas serializadas y la llamada pendiente exacta antes de entregar cada resultado. El proceso no tiene herramientas locales, credenciales de modelo, búsqueda de proyectos ni conexión de red. La [ejecución observada](tests/evidence/native-harness.json) coincidió con los siete casos del proceso y con el caso independiente del registro. Esta prueba del SDK usa entradas simuladas y límites explícitos. Aún se necesitan una imagen cualificada para producción y un proveedor real.

## Comparar las pruebas registradas de los SDK

```sh
dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --test harness_evidence
```

Las [observaciones guardadas](tests/evidence/native-harness.json) identifican el binario de Node y el árbol del SDK preparado o el ejecutable de Rig y su archivo de bloqueo de dependencias. Los dos procesos usaron entrada y salida privadas, el mismo modelo simulado, presupuesto y perfil de aislamiento en el mismo anfitrión Apple arm64. Pi envió el cuerpo de la solicitud de OpenAI a un interceptor local de fetch. Rig serializó su llamada nativa al modelo para el controlador. La captura conserva los recuentos de bytes, resúmenes SHA-256, alias y resúmenes normalizados de esquemas. La prueba recalcula los esquemas a partir del catálogo MCP privado. Nunca guarda instrucciones, respuestas ni credenciales.

| Acceso | Pi 1.12.0 | Rig 0.47.2 | Goose 1.64.0 |
| --- | --- | --- | --- |
| Identidad y ruta | Sesión nueva, clave de prueba, sin sockets | Proceso nuevo, canal privado, sin sockets | Token efímero local para un puerto simulado |
| Espacio de trabajo | Alias con prefijo `workspace_` para las tres herramientas aprobadas | Tres alias sin prefijo | Sin acceso concedido |
| Lectura y edición | Leer cualquiera de los dos archivos aprobados, proponer un parche solo para `src/lib.rs` | Mismo alcance | Bloqueado al inicio |
| Pruebas, publicación e intérprete | Solo solicitar `rust-test@3`, sin ejecución ni envío | Mismo alcance | Bloqueado al inicio |
| Catálogo vacío | Sin herramientas | Sin herramientas | `load_skill` inesperado, cero admisiones |
| Tras revocar la concesión superior | Se rechazan la solicitud obsoleta al modelo, `tools/list` y la solicitud directa de prueba | Mismos rechazos | Sin probar |
| Durante la cancelación | Se rechazan el descubrimiento y el parche directo, se detiene el proceso | Mismos rechazos | Sin probar |

El cambio del registro conservó la revisión publicada. Los agentes usaron el espacio de prueba independientemente de los ensayos de Git y de la máquina virtual. Los [ensayos instalados de Rig y Pi](../../bench/results/2026-12-28-spec17-connected/README.es.md) usan un perfil conectado independiente con un modelo programado. ZeroClaw y la implementación independiente de Pi en Rust con licencia restringida siguen sin cualificar.

El controlador y Rig usaron compilaciones de Rust `release` con `opt-level = "s"` y `codegen-units = 1`. Node informó `Release` sin depuración. El registro incluye los resúmenes SHA-256 de los tres ejecutables.

| Tarea de revisión medida | Archivos preparados | Bytes preparados | Primera herramienta, inicial / repetición (ms) | CPU del proceso, inicial / repetición (ms) | Memoria física máxima del proceso, inicial / repetición (bytes) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Pi con Node 24.21.0 | 16 294 | 192 340 184 | 923,273 / 447,099 | 568,162 / 562,171 | 143 444 448 / 144 034 320 |
| Proceso de Rig | 1 | 1 781 584 | 109,182 / 7,643 | 7,983 / 6,938 | 1 605 968 / 1 589 584 |

El reloj comienza al lanzar el proceso tras la preparación. Cada repetición inicia un proceso nuevo después de los demás casos y conserva las cachés del anfitrión. Darwin midió el tiempo de CPU y la memoria física máxima hasta el último mensaje privado. Ninguna ejecución usó una imagen OCI ni una máquina virtual, por lo que faltan las mediciones de imagen y memoria de la máquina invitada. Estas dos muestras no permiten determinar el percentil 95 en frío y en caliente ni clasificar el rendimiento.

Ambos SDK produjeron dos revisiones pendientes con ocho procesos nuevos. Cada turno simulado completo registra 40 tokens de entrada, incluidos 8 en caché, y 8 de salida, incluidos 2 de razonamiento. Las tarifas sintéticas de 2, 1, 4 y 6 microunidades para entrada ordinaria, entrada en caché, salida visible y razonamiento dan 108 por turno y 432 por revisión de cuatro turnos. Incluidos los casos negativos, 11 turnos completos cuestan 1188 y el flujo interrumpido mantiene otras 224 en reserva. Al dividir entre las dos revisiones pendientes se obtienen 594 por revisión y 706 incluyendo la reserva. Estos precios de prueba excluyen la infraestructura y no permiten estimar una factura de proveedor.

## Evidencia y requisitos pendientes

En Apple arm64 con macOS 27.3.1, Git 2.54.0 superó once pruebas del repositorio. La interfaz de línea de comandos recuperó las dos respuestas perdidas y abrió una revisión local. Node 24.21.0 y Pi 1.12.0 superaron siete casos del SDK y el del registro. La revisión admitió cuatro llamadas al modelo, un parche y una solicitud pendiente, sin iniciar pruebas. El catálogo vacío no expuso herramientas. La falta de herramientas y la ampliación del esquema impidieron todas las llamadas al modelo. La revocación y la cancelación detuvieron la ejecución tras una única admisión en cada caso. El comando confirmó la limpieza.

La comprobación de aislamiento cubre únicamente esta prueba local. El sitio aún requiere verificación independiente del ejecutor, una imagen y un perfil de aislamiento cualificados, una máquina virtual dedicada sin conexión para código arbitrario, observaciones de confianza del anfitrión, autorización real del propietario y del revisor, y un conector de publicación inscrito por separado. Estos resultados no establecen aptitud para producción ni comparaciones de calidad, coste o rendimiento de modelos reales.

## Verificar la transmisión y la contabilidad de modelos

```sh
dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --lib pilot::model
```

El [adaptador de modelos](src/pilot/model/mod.rs) es una biblioteca opcional independiente. Su coordinador administra un diario SQLite privado. El servicio de inscripción debe verificar al propietario humano, la concesión vigente y todos los superiores antes de proporcionar una sesión y una cadena de presupuestos. La sesión fija el modelo, la ruta, la región, la política de datos, la revisión de precios, la cuenta del proveedor, las raíces de confianza, la clave de firma y la evidencia de que el proveedor impone los máximos exactos de tokens. La clave de caché cambia con el sujeto, los permisos, el modelo y el intento. Los intentos nuevos nunca heredan el historial.

Cada autorización de envío reserva el importe entero máximo, los tokens, la solicitud y el tamaño del cuerpo saliente contra todos los presupuestos superiores. Solo el conector recibe la credencial del proveedor. Envía una solicitud de chat exclusivamente textual con TLS 1.3, sin redirecciones, rutas alternativas ni reintentos automáticos. Comprueba la sesión antes de cada entrega de texto y cada 100 ms durante las esperas de red. Rechaza las llamadas a herramientas, las dimensiones de consumo inesperadas y los modelos sin aprobar. El diario conserva resúmenes y cantidades sin instrucciones, respuestas del modelo ni secretos del proveedor.

Los contadores del flujo son provisionales. La factura final debe firmarse con la clave Ed25519 inscrita sobre el par JSON canónico `["litek8s.actors/model-invoice/v1", payload]`. La contabilidad comprueba la operación, el resumen de la solicitud, la cuenta, el modelo, la revisión de precios, la solicitud del proveedor, el recibo, el consumo y el importe entero. Las reglas de inclusión del razonamiento y la caché son explícitas. Los contadores desconocidos mantienen la reserva completa hasta que llegue evidencia firmada, incluso tras una cancelación o un reinicio.

Seis pruebas cubrieron el proveedor TLS local, los flujos bloqueados o interrumpidos, los cambios de cuenta y de ruta, los procesos hijos simultáneos y las facturas duplicadas o tardías. Las pruebas usan datos sintéticos y raíces de confianza efímeras. No se han cualificado modelos externos, rutas del sitio, canales de facturación ni presupuestos compartidos de producción.

## Reproducir un intento gestionado con un proceso local

Ejecuta la prueba en Linux con acceso a los metadatos de procesos o en macOS. Las [cuatro pruebas del ciclo de vida](tests/standalone.rs) necesitan un directorio temporal privado y permiso para iniciar el mismo ejecutable de prueba.

```sh
dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --test standalone
```

El [adaptador local](src/runner/standalone.rs) reproduce la cola gestionada en un diario desechable. Fija el resumen del ejecutable y claves distintas de asignación y verificación del host antes de aprobar una única tarea de latido. El hijo recibe una clave pública y un socket privado. El host verifica el proceso aún sin recoger y su imagen antes de cada autorización firmada de hasta 1,5 segundos. Aunque el socket siga abierto, el proceso hijo debe terminar por su propio temporizador al dejar de recibir renovaciones. Un cambio de permisos o la cancelación impiden renovar. El reemplazo sigue bloqueado tras reabrir el diario hasta que el host verifique la salida del proceso y la eliminación del espacio temporal.

La asignación de Kubernetes nunca pasa al estado listo. La prueba no crea identidades de Pod, rutas, credenciales de proveedor ni opciones de ejecución en producción. Ambos firmantes pertenecen a la prueba en el mismo host. Solo se evalúa el ciclo de vida del latido. No cubre aislamiento, garantías de apagado remoto, ejecución de comandos arbitrarios ni envíos protegidos.
