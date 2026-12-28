# Especificación 17d · Entornos de ejecución de agentes

**Investigación propuesta · 27 de diciembre de 2026** · [Diseño de actores](17-actor-extensions.md) · [Plan de implementación](17a-actor-implementation.md) · [Componentes](17c-actor-components.md) · [Inglés](../../specs/17d-agent-environments.md)

Ana pide a un agente que corrija una prueba de Rust que falla. Puede leer una instantánea y proponer un parche sin ejecutar el código del repositorio. Ejecutar [`cargo test`](https://doc.rust-lang.org/cargo/commands/cargo-test.html) cambia el riesgo. Los [scripts de compilación](https://doc.rust-lang.org/cargo/reference/build-scripts.html) y las [macros procedurales](https://doc.rust-lang.org/reference/procedural-macros.html) pueden ejecutar código de dependencias antes de la primera prueba. Enviar la corrección al repositorio es una tercera decisión, incluso si la prueba tiene éxito.

**Situación actual.** La [plantilla fija de Job](../../../src/agent_runs/template.rs) y las [pruebas](../../../src/agent_runs/tests.rs) cubren una imagen de confianza, restricciones del Pod, almacenamiento temporal limitado y una identidad opcional para la pasarela. Los Jobs de confianza normales tienen acceso ordinario a la red. [La ejecución de código sin confianza está desactivada](16j-agent-runs.md). La primera prueba de actores sigue limitada a una operación de inventario de confianza. Los siguientes perfiles describen trabajo posterior.

## Elegir el aislamiento antes del arranque

Clasificar la carga según lo que su imagen, entradas y programas auxiliares puedan ejecutar o alcanzar. Un compilador firmado puede ejecutar entradas hostiles. Una microVM puede enviar datos privados a un destino autorizado.

| Trabajo solicitado | Capacidades aprobadas | Aislamiento mínimo propuesto |
| --- | --- | --- |
| Acción fija de servicio | Invocar una operación versionada del conector con argumentos validados. Sin comandos locales. | Job OCI restringido y aprobado con ruta de pasarela verificada |
| Revisar o editar | Leer archivos normales seleccionados. Opcionalmente escribir un parche limitado en una capa privada. Tratar la configuración del proyecto como datos. Desactivar ganchos, servidores de lenguaje e intérpretes. | Job OCI restringido con operaciones de archivo de confianza exclusivamente, sujeto a validación independiente |
| Compilar, probar o ejecutar | Iniciar una receta fija sobre una instantánea exacta. Los comandos directos de shell requieren un permiso independiente. Ambos modos pueden ejecutar código arbitrario. | MicroVM dedicada nueva por intento, sin red por defecto |
| Ejecutar un harness, complemento o servidor MCP sin confianza | Considerar disponibles para ese programa todos los archivos, credenciales y herramientas a su alcance local. | MicroVM dedicada nueva por intento. Separar en intentos distintos los programas que requieran permisos diferentes. |

Una receta limita lo que el harness puede pedir que se inicie. No puede limitar cada subproceso de una compilación. Si la sede exige aprobación independiente para cada comando, rechazar la ejecución general y ofrecer solo herramientas con tipos definidos. Nunca recurrir a un invitado compartido ni a un Pod ordinario. Este umbral propuesto para la sede sigue las [orientaciones de OWASP sobre ejecución inesperada de código](https://genai.owasp.org/agentic-applications-2026/asi05-unexpected-code-execution-rce/).

## Qué aprueba el operador

Publicar revisiones inmutables de entorno en el catálogo de actores. Cada una fija harness y configuración, esquemas de herramientas, imagen e inventario de software, reglas de espacio de trabajo, conservación y modificación, aislamiento mínimo, destinos y cuotas. El solicitante elige una revisión y puede restringirla. Rechazar campos desconocidos y capacidades obligatorias ausentes. Nunca aceptar montajes, credenciales ni plantillas de Pod del solicitante.

Aplicar [los controles de actores](17-actor-extensions.md#orden-de-evaluación) a cada capacidad. Conservar la titularidad humana, los límites de cada padre obligatorio y el presupuesto compartido en los intentos hijos. Compartir el agente con un equipo no da acceso al código, historial ni caché personales. Ninguna aprobación puede eximir del aislamiento.

Usar `POST /access/preview` y `access_preview` para explicar acciones requeridas, permitidas y bloqueadas, motivos, costes y evidencias pendientes. Mostrar qué herramientas y bibliotecas incluye la imagen fijada y qué permisos adicionales exigiría un cambio. Este fragmento muestra la solicitud de pruebas de Ana en una sede cuya VM usa una interfaz TAP sin verificar. Se abrevian las referencias para su presentación.

```json
{
  "environment": "rust-test@3",
  "harness": "recipe@1",
  "image": "rust-builder@7",
  "inputs": ["source@42", "patch@6", "vendor@9"],
  "launch": ["cargo", "test", "--frozen"],
  "arbitraryCode": true,
  "shellTool": false,
  "interactiveShell": false,
  "writable": ["scratch", "target"],
  "network": "none",
  "mcpTools": [],
  "exports": ["bounded-test-report"],
  "limits": {"cpu": 2, "memoryMiB": 2048, "scratchMiB": 4096, "seconds": 300},
  "requiredRuntime": "dedicated-microvm",
  "decision": "unavailable",
  "reason": "vm_tap_policy_unverified"
}
```

En `POST /runs`, resolver las referencias a digests inmutables. Vincular el plan completo, revisiones de política y concesión temporal al intento. Comparar las observaciones del ejecutor con ese plan antes de entregar las entradas. Informar de diferencias en `GET /runs/{id}`. Cambiar una entrada, ejecutable, destino o límite exige otra decisión e invalida las aprobaciones afectadas. La vista previa no otorga permisos.

## Un plan para aislamiento y descubrimiento

El harness gestiona el historial de conversación, llama al modelo e invoca herramientas. Suponer que cualquier proceso del contenedor o invitado puede ejercer todos los permisos disponibles allí. Imponer los límites aunque el harness ignore toda la configuración.

1. **Aplicar primero los controles.** El coordinador determina los permisos del intento. El ejecutor verifica la imagen efectiva, los [controles del kernel](https://kubernetes.io/docs/concepts/security/linux-kernel-security-constraints/), los montajes, las identidades, las cuotas y la salida del host frente al plan. La pasarela y los conectores controlan de forma independiente las operaciones de modelos y herramientas. Bloquear el arranque ante acceso excesivo, ausencia de controles obligatorios o evidencias inciertas. Desactivar las funciones opcionales que no estén disponibles. Mantener fuera las credenciales de aprobación y de proveedores.
2. **Describir el entorno verificado.** Entregar al adaptador una descripción de solo lectura sin credenciales, vinculada al intento, generación, revisión y caducidad. Incluir herramientas locales utilizables, rutas de escritura, alias de modelo aprobado, operaciones remotas y restricciones de argumentos. Generar configuración estática antes del primer turno o enviar un catálogo actualizado por un canal privado. Omitir por completo los servidores sin uso. Mostrar solo herramientas que puedan utilizar el adaptador y el modelo elegidos. Rechazar la combinación si no puede representar una herramienta obligatoria u ocultar una función integrada no permitida.
3. **Usar el mismo catálogo en todas las interfaces.** Filtrar el [descubrimiento MCP](https://modelcontextprotocol.io/specification/2026-07-28/server/tools), la búsqueda diferida, los recursos, las plantillas y las definiciones de herramientas del modelo. Probar el [filtrado de Agentgateway](https://agentgateway.dev/docs/standalone/latest/documentation/mcp/configuration-modes/) en la versión instalada. Comprobar servidor, herramienta y digest del esquema. Rechazar colisiones. Antes de enviar la solicitud al modelo, el adaptador externo contrasta las definiciones reales con el catálogo vigente, incluidas las herramientas alojadas por el proveedor. Bloquear definiciones inesperadas u obsoletas. Dar al modelo esquemas restringidos y límites en lenguaje claro. Si una acción requiere revisión, exponer únicamente una operación para solicitarla cuando esté permitido.
4. **Volver a comprobar al usar.** Un catálogo no garantiza que los argumentos futuros, los fondos disponibles o los permisos cambiantes permitan la operación. Comprobar los permisos vigentes en cada llamada. Al revocar, bloquear de inmediato las llamadas y los flujos afectados, invalidar listas y contexto en caché y pausar antes de la siguiente solicitud al modelo. Actualizar solo dentro del permiso original. Si no se pueden restringir de forma segura los montajes, las credenciales o el harness, detener el intento e iniciar otro autorizado. Aprobar una compilación nunca añade un shell al proceso de edición.

**Intento de edición de Ana.** Montar solo los dos archivos autorizados en modo de solo lectura. Permitir almacenamiento temporal privado y una única ruta a la pasarela. El ejecutor entrega al adaptador del harness una descripción como la que se muestra en este ejemplo propuesto. El adaptador resuelve los esquemas aprobados y restringe la elección de rutas y recetas del modelo a los valores indicados. Una lista vacía no expone nada. Omitir el conjunto de herramientas si su configuración interpreta una lista vacía como acceso sin restricciones.

```json
{
  "attempt": "edit-7",
  "generation": 2,
  "revision": 18,
  "expiresAt": "2026-12-27T22:05:00Z",
  "model": "code-review",
  "localTools": {"read_file": {"paths": ["src/lib.rs", "tests/stock.rs"]}},
  "mcp": {
    "workspace": {
      "propose_patch": {"paths": ["src/lib.rs"]},
      "request_test": {"recipes": ["rust-test@3"]}
    }
  }
}
```

El modelo puede solicitar una prueba y proponer un parche para un archivo. No dispone de shell, HTTP genérico ni herramienta para enviar cambios al repositorio. El conector comprueba cada ruta modificada y la receta de forma independiente. El host debe bloquear el inicio de otros programas cuando el perfil lo prometa. Si la imagen aún puede evaluar código del proyecto dentro del proceso, clasificarla como ejecución de código.

Para la prueba de Ana, el ejecutor inicia un invitado independiente con el código y el parche aprobados combinados en una instantánea de solo lectura. No entregarle ninguna credencial, ni siquiera el token de pasarela del padre. Su único canal es un protocolo limitado con el supervisor para entradas, cancelación y resultados. El host vincula ese canal al arranque verificado y exige la vigencia de la concesión del intento con independencia del supervisor del invitado. Devolver al padre un informe de tamaño limitado solo después de comprobar el destinatario y el permiso vigente.

## Controles independientes

| Superficie | Controles fuera del alcance del modelo |
| --- | --- |
| Archivos y comandos | Usar una instantánea de solo lectura, límites explícitos de ruta y tamaño y almacenamiento temporal privado. Resolver cada ruta dentro de la raíz en cada operación. Rechazar enlaces, archivos especiales y rutas que salgan de la raíz al descomprimir. Pasar argumentos tipados directamente a ejecutables fijados. Excluir rutas y sockets del host, credenciales de la API del clúster y credenciales del desarrollador. |
| MCP remoto y API | Comprobar identidad del servidor, audiencia, revisión del protocolo, [herramienta](https://modelcontextprotocol.io/specification/2026-07-28/server/tools), digest del esquema, argumentos y límites de resultados en cada llamada. Restringir también el descubrimiento. Bloquear herramientas desconocidas, llamadas de retorno y cambios pendientes de revisión. Un [servidor MCP por stdio](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio) inicia un proceso local y necesita su propia decisión de ejecución. |
| Internet | Denegar la red directa en el host antes del arranque. Para documentación, ofrecer una operación de consulta independiente con orígenes HTTPS, rutas, métodos y límites de bytes aprobados. Volver a comprobar respuestas DNS, direcciones de conexión y redirecciones. Bloquear direcciones internas, metadatos, túneles, cookies heredadas y cargas arbitrarias. |
| Datos que salen de una tarea | Comprobar las [restricciones acumuladas de las fuentes](17-actor-extensions.md#autoridad-a-lo-largo-de-una-tarea) para entradas del modelo, solicitudes web incluidas las URL, argumentos MCP, registros y exportaciones. Tratar las respuestas como datos sin confianza. Si los datos privados no pueden salir, obtener material público en una tarea limpia con entradas autorizadas de forma independiente. Importar el resultado sin entregar contexto privado al proceso de consulta. |

## Estado entre intentos

Separar la vida del actor de su espacio de trabajo. Incluso un agente permanente inicia cada intento en un entorno limpio. Vincular estas decisiones a la revisión del entorno.

| Estado | Valor predeterminado y reutilización permitida |
| --- | --- |
| Contenedor, invitado, almacenamiento temporal y cachés de compilación modificables | Desechables. Destruir tras cada intento. Nunca reanudar un invitado usado con otra identidad. |
| Espacio de trabajo del proyecto | Activación por proyecto. Importar una instantánea autorizada a un espacio nuevo. Publicar cambios contra la revisión base esperada para detectar ediciones simultáneas. |
| Historial de conversación | Efímero por defecto. Cifrar el historial conservado y aislarlo por inquilino, actor, sujeto representado y finalidad. |
| Memoria a largo plazo | Activación explícita con derechos independientes de lectura, escritura, uso compartido y borrado. Tratar como datos el texto recuperado. |
| Herramientas y credenciales | Las herramientas proceden de la imagen fijada. Emitir identidades breves por intento. Nunca restaurar tokens, secretos de proveedor ni el directorio personal del desarrollador. |

Para cada elemento conservado registrar procedencia, lectores y destinos permitidos, plazo de retención y política de borrado. Volver a comprobar al restaurar y antes de exportar, incluidos resúmenes, índices y copias en caché. Revocar de inmediato el acceso en la autoridad, invalidar el estado derivado y aplicar el borrado a las copias según la política declarada. Un cambio de titular, grupo o harness nunca migra implícitamente el estado privado.

**Cambios temporales.** Una concesión explícita puede permitir instalar dependencias aprobadas o probar una herramienta, habilidad o servidor MCP local en almacenamiento desechable de un invitado dedicado. Preparar entradas verificadas por la vía independiente de descarga. Aplicar los límites originales de archivos, red, modelo y gasto. Un nuevo ejecutable local no recibe nuevas rutas, credenciales ni entradas visibles de herramientas. Exigir un intento autorizado nuevo para ampliar el acceso. Descartar los cambios al retirar el entorno. Para conservarlos o compartirlos, reconstruir desde entradas revisadas, actualizar el inventario, firmar y aprobar una nueva revisión de entorno y repetir la validación. Nunca promover un invitado vivo.

## Qué incluye la imagen

1. **Mantener una base pequeña.** Empaquetar el ejecutable fijo, las bibliotecas necesarias y las raíces de confianza. Omitir shells, compiladores, gestores de paquetes y utilidades de red salvo necesidad explícita del perfil. El inventario indica qué programas están presentes. Controlar el acceso por separado.
2. **Empezar con una sola cadena de herramientas opcional.** Fijar arquitectura, digest de la base, `rustc`, `rustdoc`, Cargo, enlazador, biblioteca estándar de destino, entorno de C y cabeceras y bibliotecas nativas necesarias para compilar Rust. Publicar versiones, manifiesto de archivos, lista de materiales de software (SBOM) y procedencia con la [imagen firmada](17c-actor-components.md#cuándo-firmar-artefactos-y-políticas). Generar la SBOM en CI con [Syft](https://github.com/anchore/syft) o un escáner existente. Comparar la imagen de la plataforma resuelta y su inventario con la revisión aprobada, incluso al usar la caché. Si falta una biblioteca, exigir una nueva revisión de imagen evaluada.
3. **Preparar las dependencias por separado.** Aceptar un archivo de bloqueo aprobado y un [paquete local de dependencias](https://doc.rust-lang.org/cargo/commands/cargo-vendor.html) verificado. Para descargar, usar un conector independiente de registro con identidades de paquetes, versiones y hashes aprobados. Nunca ejecutar allí scripts de preparación del repositorio. Fallar si faltan dependencias. Montar entradas de solo lectura, reservar las cachés de compilación modificables para cada intento y descartarlas al terminar.
4. **Controlar la exportación.** Vincular el informe a los digests de código, parche, dependencias e imagen. Tratar informes, diferencias y binarios como entradas sin confianza. Validar rutas, tamaños y destinatarios antes de la entrega. Abrir una solicitud de cambios, modificar CI, publicar un paquete o desplegar requiere una operación autorizada propia. Usar una [compilación controlada](https://slsa.dev/spec/v1.2/build-requirements) independiente para las versiones publicadas.

## Harnesses que se evaluarán

Probar [Goose y los demás harnesses](17e-harness-adapters.md) con un contrato de adaptación común. Goose es la opción predeterminada provisional. Empezar con un proceso bajo demanda por intento y operaciones tipadas a través de la pasarela compartida. Mantener las credenciales de Kubernetes y el coordinador de actores fuera del proceso. Los siguientes experimentos siguen pendientes de validación.

| Candidato | Integración que se probará | Consideraciones |
| --- | --- | --- |
| [Goose 1.64.0](17e-harness-adapters.md#qué-probar-primero) · CLI de Rust | Probar una tarea individual y una sesión ACP privada con el mismo catálogo de la pasarela. | Verificar que un catálogo vacío no exponga herramientas en ninguno de los dos modos. Comprobar las habilidades integradas y la delegación incluso sin servidores MCP configurados. |
| [Rig v0.47.2](https://github.com/0xPlaygrounds/rig/tree/v0.47.2) · Biblioteca de Rust | Crear un proceso pequeño con [`rig-agent`](https://github.com/0xPlaygrounds/rig/blob/v0.47.2/crates/rig-agent/README.md) y `CallModel`, `CallTools` y `Done`. Registrar solo herramientas del catálogo filtrado, opcionalmente mediante [`rig-rmcp`](https://github.com/0xPlaygrounds/rig/blob/v0.47.2/crates/rig-rmcp/README.md). | Usar esta alternativa para controlar con precisión la solicitud al modelo. Debemos proporcionar el adaptador, los límites de contexto y el ciclo de sesión. Compilar en CI sin el lanzador interactivo. |
| [ZeroClaw v0.9.1](https://github.com/zeroclaw-labs/zeroclaw/tree/v0.9.1) · Binario de Rust | Probar el [recorte del historial](https://github.com/zeroclaw-labs/zeroclaw/blob/v0.9.1/docs/book/src/agents/history-management.md), [llamadas nativas a herramientas](https://github.com/zeroclaw-labs/zeroclaw/blob/v0.9.1/docs/book/src/providers/custom.md) por una pasarela compatible y un único destino MCP remoto filtrado. | Examinar los esquemas reales. Sus [reglas MCP](https://github.com/zeroclaw-labs/zeroclaw/blob/v0.9.1/docs/book/src/tools/mcp.md) pueden admitir herramientas adicionales con prefijo de servidor. Probar un almacén de sesiones privado y desechable. |
| [Docker Agent v1.174.0](https://github.com/docker/docker-agent/tree/v1.174.0) · Binario de Go | Generar [listas por conjunto de herramientas](https://docker.github.io/docker-agent/configuration/tools/#tool-filtering) y probar la [compactación](https://docker.github.io/docker-agent/guides/compaction/) con [salida JSON sin interfaz](https://docker.github.io/docker-agent/features/cli/). | Exigir funcionamiento sin socket de Docker. Comprobar el descubrimiento automático de herramientas y los datos obsoletos de sesiones. |

Mantener el [servidor de aplicaciones de Codex](https://learn.chatgpt.com/docs/app-server) como prueba independiente de programación por stdio privado en un invitado dedicado. Probar un directorio personal vacío, configuración fijada, [filtros MCP](https://learn.chatgpt.com/docs/extend/mcp?surface=cli) y la desactivación de complementos del proyecto, ganchos, actualizaciones y agentes hijos. Tratar cada solicitud de aprobación como una propuesta.

## Orden de validación

1. **Vista previa y repetición.** Simular los cuatro perfiles mediante las vistas previas de API y MCP de actores. Comprobar decisiones equivalentes, cambios de imagen, esquema o parche y revocación de un padre. Un [estudio sobre aprobaciones persistentes de comandos](https://arxiv.org/abs/2610.22987) motiva una prueba de regresión. Aprobar una ejecución nunca debe instalar una regla de permiso reutilizable.
2. **Demostrar por separado aislamiento y visibilidad.** En una sede desechable usar un cliente de pruebas aprobado con los mismos permisos y restricciones, sin controles del harness. Exigir que funcionen las operaciones permitidas y sigan bloqueados los efectos prohibidos. Capturar después en un modelo simulado los esquemas que envía el harness real. Comparar nombres, argumentos y límites con el plan y el descubrimiento MCP. Repetir tras añadir una herramienta de servidor sin aprobar, retirar el permiso de un padre y reanudar con una caché obsoleta. Un catálogo vacío debe exponer cero herramientas.
3. **Revisión y parche.** Demostrar que los ganchos del proyecto no pueden ejecutarse ni se pueden leer o modificar archivos fuera del ámbito. Incluir instrucciones en un archivo, una respuesta web y el resultado de una herramienta. Siguiendo [AgentDojo](https://arxiv.org/abs/2406.13352), probar tanto la finalización legítima como los efectos prohibidos. Enviar también directamente la solicitud prohibida. Exigir cero entregas sin autorización.
4. **Rust sin red.** Exigir [arranque dedicado y aislamiento](15-bundled-microvm-pods.md) y [controles del host](16i-egress.md). Verificar antes de ejecutar que no haya interfaz de red o que TAP bloquee el tráfico. Ejecutar un script de compilación de una dependencia y probar la ausencia de un paquete. Agotar por separado los límites de procesos, CPU, memoria, disco, salida y tiempo. Probar cancelación, partición y reinicio del nodo. Verificar caducidad local de la concesión, bloqueo de exportaciones y destrucción del invitado antes de reintentar. Comprobar que otro inquilino no vea datos anteriores.
5. **Harness conectado.** Añadir por separado un modelo mediado, una herramienta MCP remota de solo lectura y un origen de documentación. Probar IP directa, DNS, redirecciones, caída de pasarela, cambios de herramientas, interrupción de flujos y revocación durante una llamada. Exigir nueva autorización tras la recuperación. Probar por separado cada versión del adaptador.

En cada prueba, registrar fuera del proceso de trabajo el actor, intento, digest del plan, entorno real e identidad de arranque, ejecuciones autorizadas, decisiones de destino, resultados depurados, consumo y limpieza. Distinguir observaciones del host y declaraciones del invitado. Nunca prometer un seguimiento completo de subprocesos a partir de eventos del harness. Comparar en el mismo host p95 de arranque en frío y en caliente, memoria máxima del host incluida la VM, transferencia de imágenes, tiempo de CPU y coste por tarea completada. Mantener desactivadas las combinaciones fallidas o sin probar.
