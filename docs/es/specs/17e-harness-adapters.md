# Especificación 17e · Harnesses de agentes intercambiables

**Diseño propuesto · 27 de diciembre de 2026** · [Entornos](17d-agent-environments.md) · [Implementación](17a-actor-implementation.md) · [Casos de adaptadores](../../specs/17-harness-cases.json) · [Inglés](../../specs/17e-harness-adapters.md)

Ana debería poder pedir a otro harness que revise los mismos dos archivos con idénticas herramientas, identidad, presupuesto y reglas de aprobación. El administrador puede cambiar el valor predeterminado sin migrar agentes existentes. Ningún harness ha superado aún las pruebas de la sede. La prueba de inventario no requiere ninguno.

## Qué probar primero

**Goose es la opción predeterminada provisional** para los entornos nuevos que necesiten un harness. Lo elegimos porque [Goose forma parte de la Agentic AI Foundation](https://aaif.io/projects/goose) de Linux Foundation. Validar primero su imagen de trabajo. Mantener Rig, Pi y ZeroClaw como alternativas para comparar con el mismo contrato. Cada imagen debe superar las mismas pruebas para cada perfil que declare compatible.

| Candidato evaluado | Ejecución | Trabajo del adaptador |
| --- | --- | --- |
| [Goose 1.64.0](https://github.com/aaif-goose/goose/releases/tag/v1.64.0) · Rust | Usar `goose run` para una tarea o `goose acp` por stdio privado para una sesión interactiva. Proporcionar solo la ruta del modelo y las extensiones aprobadas. | Desactivar la [asignación automática de nombres de sesión](https://goose-docs.ai/docs/guides/environment-variables/) para evitar una llamada adicional al modelo. Comprobar si [`load_skill`](https://github.com/aaif-goose/goose/blob/v1.64.0/crates/oi-kit-agent/src/skills/operation.rs) aparece en la solicitud real al modelo incluso con las extensiones del perfil desactivadas. Si sigue visible una herramienta sin aprobar, marcar el perfil como no disponible. |
| [Pi 1.12.0](https://github.com/earendil-works/pi/releases/tag/v1.12.0) · MIT | [SDK de TypeScript en Bun o Node.js](https://github.com/earendil-works/pi/blob/v1.12.0/packages/coding-agent/docs/sdk.md). Usar sesiones en memoria, transmisión progresiva y [compactación automática](https://github.com/earendil-works/pi/blob/v1.12.0/packages/coding-agent/docs/compaction.md). | Proporcionar el cargador de recursos y herramientas personalizadas explícitas. Omitir el descubrimiento del proyecto. El SDK y la CLI cargan valores distintos por defecto. Con [MCP nativo](https://github.com/earendil-works/pi/blob/v1.12.0/packages/coding-agent/docs/mcp.md), comprobar accesos indirectos mediante `codemode` y `tool_search`. |
| [Rig 0.47.2](https://github.com/0xPlaygrounds/rig/releases/tag/v0.47.2) · MIT | Precompilar un proceso en Rust con [`rig-agent`](https://github.com/0xPlaygrounds/rig/blob/v0.47.2/crates/rig-agent/README.md). Gestionar `CallModel`, `CallTools` y `Done`. Registrar las [herramientas MCP](https://github.com/0xPlaygrounds/rig/blob/v0.47.2/crates/rig-rmcp/README.md) elegidas. | Gestionar el presupuesto de historial, compactación, almacenamiento de sesiones y cancelación en el proceso. Permite controlar directamente la solicitud al modelo. Medir esta compilación por separado del [harness interactivo](https://github.com/0xPlaygrounds/rig/blob/v0.47.2/crates/rig-harness/README.md). |
| [ZeroClaw 0.9.1](https://github.com/zeroclaw-labs/zeroclaw/releases/tag/v0.9.1) · MIT o Apache-2.0 | Iniciar un proceso en Rust mediante [ACP privado](https://github.com/zeroclaw-labs/zeroclaw/blob/v0.9.1/docs/book/src/channels/acp.md) con [recorte del historial](https://github.com/zeroclaw-labs/zeroclaw/blob/v0.9.1/docs/book/src/agents/history-management.md) y estado desechable. Probar [llamadas nativas](https://github.com/zeroclaw-labs/zeroclaw/blob/v0.9.1/docs/book/src/providers/custom.md) en la ruta del modelo elegido. | Generar el perfil. La [selección de herramientas MCP](https://github.com/zeroclaw-labs/zeroclaw/blob/v0.9.1/docs/book/src/tools/mcp.md) puede admitir herramientas adicionales con prefijo de servidor. Usar `deny_all_tools` para un catálogo vacío. Reiniciar al cambiar los conjuntos de servidores. |
| [pi_agent_rust 0.9.0](https://github.com/Dicklesworthstone/pi_agent_rust/releases/tag/v0.9.0) · Licencia restringida | Agente de programación en Rust con [SDK](https://github.com/Dicklesworthstone/pi_agent_rust/blob/v0.9.0/docs/sdk.md), fábricas de herramientas y compactación de sesiones. | Probar por separado `ExplicitBuiltinTools`, [configuración MCP](https://github.com/Dicklesworthstone/pi_agent_rust/blob/v0.9.0/docs/tools/mcp-configuration.md) y extensiones. Darle adaptador y pruebas propios. La [cláusula de la licencia](https://github.com/Dicklesworthstone/pi_agent_rust/blob/v0.9.0/LICENSE) restringe el uso por determinadas partes y la redistribución. Excluirlo de la distribución. Evaluarlo solo donde esté autorizado. |

**Alojamiento en fundaciones.** A 27 de diciembre de 2026, Pi, Rig, ZeroClaw y pi_agent_rust no figuraban en las listas consultadas de [CNCF](https://www.cncf.io/projects/), [Sandbox](https://www.cncf.io/sandbox-projects/), [Linux Foundation](https://www.linuxfoundation.org/projects), [LF AI & Data](https://lfaidata.foundation/projects/) ni [Agentic AI Foundation](https://aaif.io/projects). [LFX Insights](https://insights.linuxfoundation.org/docs/introduction/lf-oss-index) también sigue proyectos externos.

## Cambiar el valor predeterminado

Registrar una imagen de trabajo aprobada por revisión del adaptador. Empaquetar juntos el punto de entrada fijo, las dependencias y la descripción de capacidades. Fijar versión exacta del proyecto, digest de la imagen, arquitectura de destino, protocolos de modelo y MCP compatibles, requisitos de aislamiento y perfiles validados. El ejemplo supone que las tres entradas del catálogo se han validado. `goose@1` identifica la revisión 1 del adaptador de Goose.

```json
{
  "integrations": {
    "harness": {
      "default": "goose@1",
      "allowed": ["goose@1", "rig@1", "pi@1"]
    }
  }
}
```

El valor predeterminado completa una elección omitida al preparar un entorno. La sede y el actor deben permitir la versión elegida. Fijarla antes de la revisión humana. Si el administrador cambia después el valor predeterminado a `rig@1`, el entorno publicado de Ana sigue usando `goose@1`. Para migrar a Ana, previsualizar el entorno nuevo, comparar acceso, destinos de datos, imagen y coste, y aprobar la revisión. Seguir el mismo proceso para volver atrás. Si el adaptador no está disponible, explicar el motivo y detenerse. Nunca sustituir un harness durante un intento.

## Un contrato de ejecución

El ejecutor inicia la imagen como Job bajo demanda. Mantener en esa imagen las dependencias del SDK, la traducción RPC y la configuración del harness. Un adaptador local puede usar [Agent Client Protocol](https://agentclientprotocol.com/protocol/v1/initialization) por stdio privado o invocar una biblioteca directamente. No exponer credenciales del clúster, un terminal general ni un servicio de archivos del host. El ejecutor no requiere un cliente para cada harness.

**Conexión.** En la prueba con red, indicar disponibilidad con la revisión fijada y obtener el plan por una ruta vinculada al intento en la pasarela existente. Empezar solo tras la verificación independiente del ejecutor. Enviar por esa ruta únicamente el progreso y un resultado final. Deduplicar reintentos idénticos de eventos y poner en cuarentena los contradictorios. Usar un canal de control privado para cancelación y caducidad. Mantener las [compilaciones sin red](17d-agent-environments.md) desconectadas.

| Fase | Comportamiento obligatorio |
| --- | --- |
| Resolver | Intersecar las capacidades registradas con el [entorno verificado](17d-agent-environments.md#un-plan-para-aislamiento-y-descubrimiento). Informar de requisitos ausentes con `unavailable` antes de entregar entradas o gastar dinero. Mostrar las funciones opcionales omitidas en la vista previa. |
| Iniciar | Proporcionar el plan de solo lectura, la entrada aprobada de la tarea, el alias de modelo y los esquemas de herramientas filtrados. Autenticarse en la pasarela con la identidad del intento. Empezar con estado privado vacío. Comprobar la revisión del catálogo y los digests de esquemas antes de la primera solicitud al modelo. |
| Ejecutar | Enrutar llamadas al modelo y herramientas remotas por la pasarela. Asignar de forma unívoca cada nombre nativo de herramienta a una operación canónica. Rechazar colisiones, argumentos más amplios, herramientas adicionales y versiones desconocidas de esquema. Comprobar tanto el [descubrimiento MCP](https://modelcontextprotocol.io/specification/2026-07-28/server/tools) como la solicitud real al modelo. Cada efecto sigue requiriendo una decisión vigente del conector. |
| Informar | Devolver progreso limitado, referencias a solicitudes, salida final o fallo por el canal de resultados del intento. Correlacionar por ejecución, generación, intento y secuencia. Tratar el consumo y la finalización declarados como observaciones. La contabilidad utiliza evidencias de la pasarela y del proveedor. |
| Detener | Revocar primero en la pasarela. Pedir la cancelación, imponer el plazo desde fuera y confirmar la limpieza. Mantener los efectos inciertos para conciliación. Cambiar de harness solo en un nuevo intento autorizado. Conservar presupuesto compartido e identificadores de operación. Solo pueden transferirse instantáneas de entrada, resúmenes y artefactos aprobados. Nunca copiar sesiones nativas, cachés, credenciales ni llamadas pendientes a herramientas. |

Tratar los comandos nativos de subagentes e instalación como propuestas. Tramitar la creación de hijos mediante el [coordinador](17-actor-extensions.md#sucesión-y-agentes-hijos-autónomos) y los cambios de entorno según las [reglas de estado](17d-agent-environments.md#estado-entre-intentos). Desactivar delegación y descubrimiento automáticos cuando el adaptador no pueda mediarlos. Rechazar el perfil si el proceso aún puede ejercer permisos sin declarar.

## Cómo validar un adaptador

Ejecutar los [casos comunes](../../specs/17-harness-cases.json) para cada imagen y perfil con reloj fijo, modelo simulado y servicio aislado de espacio de trabajo. Para facilitar la sustitución, servir las tres herramientas desde la pasarela, incluida la lectura que era local en [el ejemplo de Ana](17d-agent-environments.md#un-plan-para-aislamiento-y-descubrimiento). Usar la misma instantánea sin montar el repositorio. Esta es otra revisión del entorno. El servicio permite leer dos archivos, proponer un parche y solicitar una prueba. La prueba requiere revisión y nunca se inicia en esta simulación. Ejecutar `switch-default` una vez sobre el catálogo con entradas simuladas. No requiere procesos instalados.

Comparar el conjunto exacto de herramientas tras resolver los alias en el descubrimiento y en cada llamada al modelo. Tratar los parámetros enumerados como listas cerradas de valores. Aplicar cada caso por separado sobre los datos iniciales. Observar desde fuera del proceso el resultado indicado, incluido el número de llamadas que llegaron al modelo y solicitudes registradas en la bandeja. Ejecutar por separado las [pruebas de aislamiento](17d-agent-environments.md#orden-de-validación). Exigir todos los casos para el perfil anunciado. Registrar combinaciones sin soporte y repetir tras actualizar.

Medir ejecuciones idénticas en el mismo host, con igual clase de aislamiento, modelo y presupuestos. Informar de bytes de la imagen, tiempo en frío y en caliente hasta la primera herramienta, memoria máxima del proceso e invitado, CPU por tarea, tokens de entrada y en caché, tareas completadas y coste total por éxito incluidos los fallos. Separar el coste del modelo simulado de la calidad con un modelo real. El tamaño de descarga y las estrellas no determinan qué proceso es más ligero.
