# Especificación 17c · Ejecución de actores e integraciones opcionales

**Valores propuestos · 27 de diciembre de 2026** · [Diseño](17-actor-extensions.md) · [Plan de implementación](17a-actor-implementation.md) · [Estándares e investigación](17b-actor-evidence.md) · [Inglés](../../specs/17c-actor-components.md)

**Crear un ejecutable Rust, `litek8s-actors`, independiente de litek8s.** Distribuirlo como binario nativo y una imagen OCI. Ejecutar juntos la API de actores y el servidor MCP en el contenedor del coordinador sobre litek8s. Ofrecer una CLI ligera como opción de compilación. Mantener la interfaz gráfica de gestión en otro proyecto. La sede protegida añade un programa Rust existente, [Agentgateway](https://github.com/agentgateway/agentgateway). Un clúster litek8s normal no depende de ninguno de los dos.

## Qué queda en ejecución

| Perfil | Procesos residentes de la extensión por sede | Funciones disponibles |
| --- | --- | --- |
| Sin extensión | **0** | Sin añadir código, tablas, observaciones ni puertos de escucha en litek8s. |
| Ensayo sin conexión | **1** coordinador | Identidades e inventario sintéticos, comprobaciones nativas de CEL Policy YAML y Cedar, aprobaciones por API, costes, comprobantes y recuperación. Funciona sin clúster. |
| Solo gestión (`management`) | **1** Pod coordinador | Cuentas reales, delegación, solicitudes, revisión y auditoría mediante API y MCP privados. Sin ejecución, cliente de Kubernetes ni pasarela compartida. |
| Sede HTTP protegida (`trusted-http`) | **4** en total · coordinador, ejecutor, conector y pasarela compartida | Identidades reales y un Job de confianza en un host Linux. Una escritura de inventario con lecturas auxiliares. Si ya hay una pasarela compatible se reutiliza y solo se añaden tres procesos. |

Estas cifras cubren un dominio de confianza y suponen que el clúster ya proporciona las comprobaciones de asignación necesarias. Si se requiere un [adaptador del clúster](#permisos-de-kubernetes) independiente, incluir su proceso y memoria en el total medido del sitio. Contar la pasarela aunque sea compartida. Contabilizar por separado aplicación SaaS, Jobs activos, monitores del entorno de ejecución y clientes breves. Sin proxy por actor, servidor de base de datos, cola externa, servidor de paneles ni recopilador. El perfil protegido exige una pasarela validada. Su ausencia impide el envío. El [objetivo pendiente de medición](17a-actor-implementation.md#objetivos-técnicos-propuestos) es de 64 MiB de PSS en reposo para los cuatro servicios juntos.

## Distribución de contenedores

1. **Instalar primero la gestión.** En un espacio dedicado como `actors-system`, desplegar una réplica del coordinador, un Service `ClusterIP` privado y un volumen persistente cifrado para SQLite. Detener y bloquear al escritor anterior antes de sustituirlo para mantener un único escritor. Servir `/v1alpha1` y `/mcp` en el mismo puerto TLS privado. Dar a los clientes autorizados una ruta de red privada sin exigir `kubectl port-forward` ni acceso al proxy de la API de Kubernetes.
2. **Añadir la ejecución explícitamente.** Desplegar el ejecutor y el conector en Pods separados desde la misma imagen fijada. Dar a cada uno ServiceAccount, identidad de servicio y montajes propios. Servir las asignaciones y adjudicaciones en un puerto interno independiente con TLS mutuo, excluido del Service de clientes. Autorizar a cada identidad de servicio solo para sus propios métodos. La pasarela sigue bajo control del operador en el puente actual del host. Ejecutar los Jobs de inquilinos en otro espacio como `actors-jobs`. El ejecutor no puede crear Pods ni cambiar cargas en `actors-system`.
3. **Limitar privilegios del clúster.** Configurar `automountServiceAccountToken: false` en los Pods de servicio. En el perfil de ejecución básico, proyectar explícitamente un token de corta duración para la API de Kubernetes solo en el ejecutor. Vincular su Role en el espacio de los Jobs. Mantener fuera de ese espacio las credenciales de actores, claves de proveedor y registro. Las proyecciones de los Jobs de confianza solo sirven para la pasarela. Verificar montajes efectivos, rutas de red y permisos tras la admisión.

## Qué construiremos

| Modo del mismo ejecutable | Funciones integradas | Credenciales y estado |
| --- | --- | --- |
| `coordinator` | Servir HTTPS y [rmcp](https://github.com/modelcontextprotocol/rust-sdk) en un proceso. Resolver identidades, dirigir las comprobaciones de permisos, registrar titularidad, concesiones y aprobaciones, y exponer bandeja, auditoría y costes. | Único escritor del registro. Raíces de confianza de actores, claves del servidor y credenciales acotadas para integraciones de identidad o políticas habilitadas. Sin credenciales de clúster, token del ejecutor ni claves de aplicaciones de destino. |
| `runner` | Obtener asignaciones tipadas. Conciliar Jobs aprobados, verificar el Pod efectivo, vincular el intento, detenerlo y confirmar limpieza. | Identidad de servicio de actores y ServiceAccount de Kubernetes separadas. Usar esta última para los Jobs dedicados, sus cuentas y los Pods asignados. Sin derechos de aprobación, gasto o proveedor. |
| `connector` | Implementar la acción HTTP tipada. Verificar solicitante y destino real, seguir las restricciones de origen, obtener una adjudicación, enviar una vez y conciliar comprobantes o marcadores de cierre. | Destino privado. Montar solo la credencial del proveedor elegido. Sin credenciales del clúster ni acceso directo al registro. |
| Adaptador stdio opcional | Conectar un cliente MCP local a las mismas herramientas de actores. Terminar al cerrar la sesión. | Usar una credencial de actor dedicada. Sin kubeconfig ni sesión de revisor heredada. |
| CLI opcional | Consultar acceso, solicitar cambios, revisar, revocar y exportar mediante la misma API. | Usar la autoridad del solicitante autenticado. Una decisión humana requiere una sesión independiente del revisor. |

Ejecutar cada servicio con su propia identidad y montajes separados. Compartir un conector entre acciones solo si comparten credencial y dominio de confianza. Para el ensayo de inventario nativo la aplicación debe exigir sus reglas de negocio, registrar el efecto junto al comprobante e implementar la [recuperación](17-actor-extensions.md#resolver-un-efecto-incierto). El ensayo simula el inventario dentro del coordinador. La prueba de sede usa una aplicación de inventario independiente para comprobar la recuperación entre fallos de procesos distintos.

### Por qué el ejecutor usa la API de Kubernetes

Las [herramientas actuales de `litek8s mcp`](../../../src/mcp/tools.rs) ya inician, consultan, hacen avanzar y cancelan Jobs de confianza. Llaman a la [misma implementación que la CLI](../../../src/agent_runs/mod.rs). Conservarlas para las ejecuciones existentes. El [cliente actual](../../../src/agent_runs/live.rs) puede activar el Job antes de que responda `agent_run_start` salvo que esté pendiente una concesión para la imagen. Esperar esa concesión no establece una asignación de actor.

El ejecutor protegido debe registrar los UID de Job y ServiceAccount mientras el Job sigue suspendido. Después debe verificar de forma independiente el Pod efectivo antes de permitir llamadas. Gestiona la limpieza incluso sin clientes MCP conectados. Solo un escritor puede controlar cada Job. Nunca dar al modelo las credenciales del ejecutor. El destino MCP del coordinador nunca invoca el servidor MCP del clúster.

**kube-rs es opcional.** Es una biblioteca cliente Rust enlazada con el ejecutor. No añade servicios al clúster. Empezar con sus [operaciones de API por espacio de nombres](https://docs.rs/kube/latest/kube/api/struct.Api.html) para evitar mantener otro transporte de Kubernetes. Comparar con el cliente Hyper existente bajo [las mismas pruebas](17a-actor-implementation.md#comprobaciones-de-integración). El planificador, controlador de Jobs y entorno de ejecución del nodo siguen en litek8s.

### Permisos de Kubernetes

Usar [el ejemplo de roles y vinculaciones](../../specs/17-runner-rbac.yaml) como instantánea de una asignación. El administrador controla las vinculaciones. El ejemplo vincula los permisos de Pods directamente al ejecutor. Usar esta variante solo si el clúster puede garantizar las comprobaciones de identidad y revocación descritas a continuación. El ejecutor usa `actors-system/litek8s-actors-runner` para llamar directamente a litek8s y gestionar Jobs aprobados y sus ServiceAccounts en `actors-jobs`. El controlador de Jobs crea los Pods. Dar al instalador opcional de aplicaciones su propia identidad. Nunca copiar el Role de Jobs en el espacio de una aplicación externa para compartir un Pod.

1. **Comprobar la instalación.** Exigir RBAC en modo de aplicación efectiva. Comprobar cada verbo necesario con `SelfSubjectAccessReview` y verificar denegaciones mediante solicitudes reales. Revisar permisos acumulados, incluidas las vinculaciones de grupo. Publicar solo capacidades permitidas y ausentes para asignaciones autorizadas en `GET /integrations` y `access_preview`. Bloquear el inicio si faltan permisos o el alcance es excesivo. Kubernetes vuelve a autorizar cada solicitud.
2. **Resolver las asignaciones en el clúster.** El administrador preautoriza un conjunto de cargas. Un adaptador de confianza del clúster bajo la autoridad del administrador verifica la asignación y los UID de los controladores y publica solo los nombres y UID de los Pods correspondientes. Conciliar sustituciones solo para un controlador autorizado. Para un Pod importado exigir la selección exacta del administrador. Nunca deducir permisos de etiquetas. Exigir [acceso de gestión](17-actor-extensions.md#gestión-de-pods) confirmado antes de habilitar el intento.
3. **Acotar el Role de Pods.** Para `readOnly` conservar solo `get`, `list` y `watch`. Para `fullControl` añadir `patch`, `update` y `delete`. Con [reglas RBAC por nombre](https://kubernetes.io/docs/reference/access-authn-authz/rbac/#referring-to-resources), listar u observar cada nombre concedido mediante `fieldSelector=metadata.name=example-managed` y combinar los resultados autorizados. Eliminar la regla o vinculación al retirar el último nombre. Un `resourceNames` vacío permite todos los nombres.
4. **Aplicar la identidad y la retirada.** RBAC por sí solo no distingue [un Pod de sustitución con el mismo nombre](https://kubernetes.io/docs/concepts/workloads/pods/pod-lifecycle/) ni termina un flujo ya autorizado. Si se pueden reutilizar nombres o mezclar cargas, canalizar el acceso a Pods por un endpoint de confianza del clúster que compruebe UID y revisión de la concesión antes de devolver datos o transmitir una modificación. Comprobar cada evento observado, incluida la instantánea inicial. Dar solo a ese endpoint el Role subyacente de Pods. Eliminar vías directas alternativas. Usar precondiciones de UID y `resourceVersion` según corresponda, ocultar metadatos ajenos y cerrar flujos al revocar. Rechazar la incorporación si no se pueden cumplir estas garantías.
5. **Comprobar el control indirecto.** Antes de confirmar la retirada, bloquear asignaciones obsoletas y reintentos de limpieza. Comprobar actualizaciones y eliminación del recurso padre, recolección de basura, caducidad del Job y reconciliación de la instalación. Si un Role más amplio o un controlador aún expone o controla el Pod, indicar que el traspaso está incompleto y exigir al administrador que reduzca el alcance o coordine primero el traspaso del controlador. Nunca eliminar el controlador de forma implícita para desvincular un Pod.

### Qué hace el conector

Un responsable de almacén aprueba tres unidades de SKU-42 en Oeste para R-17. La pasarela verifica al solicitante y enruta la solicitud. El conector de inventario construye la petición al proveedor con esos campos exactos y rechaza una unidad adicional u otro almacén. Pide al coordinador que consuma la aprobación y reserve presupuesto. Solo el ganador envía, con la credencial del proveedor y el identificador estable de operación. Si se pierde la respuesta, el conector consulta el comprobante. El agente nunca recibe una clave general de inventario.

Usar un conector separado para proteger una API más amplia o aislar un secreto del proveedor. Una aplicación que implemente el mismo contrato de adjudicación, origen, idempotencia y recuperación podrá incorporar esa lógica tras validarse. Mantener un proceso separado en el primer ensayo.

### Niveles de integración SaaS

Registrar cada aplicación con un titular humano verificado. Publicar el **máximo nivel demostrado por ruta** en la comprobación previa, la vista previa de acceso y `GET /integrations`. Indicar qué tráfico evita la ruta, qué credenciales siguen operativas y qué efectos no pueden verificarse. Bloquear la garantía solicitada si alguna vía utilizable elude sus controles.

| Nivel | Controles de la sede | Límite |
| --- | --- | --- |
| Sin modificar | Situar una aplicación existente tras una entrada autenticada. Aplicar aislamiento de carga, control de salida del host, cuotas y registros de acceso donde sea posible. Sin SDK obligatorio. | Observar un inicio de sesión o respuesta HTTP no demuestra decisión por objeto, coste ni cambio confirmado. |
| Integrada con pasarela | Enrutar un método y ruta aprobados por una pasarela obligatoria y un conector tipado. Comprobar esquemas de argumentos, derechos del actor, aprobación y límites de solicitudes. | Rechazar alternativas sin mediación. Mantener pendientes las escrituras inciertas cuando la aplicación carezca de evidencia definitiva. |
| Nativa | La aplicación verifica inquilino, objeto, campos y precondiciones al confirmar el efecto y comprobante. Verificar deduplicación de operaciones, cierre y listado de recuperación. | Validar cada acción por separado. El servicio de inventario sintético prueba este nivel. |

**Gestión opcional del ciclo de vida.** Una definición versionada de aplicación indica titular, inquilino, imagen, referencias de configuración y secretos, identidad, rutas y niveles de integración, cuotas, escalado, DNS, certificados, almacenamiento, copias y retención. Previsualizar cambios de recursos y permisos antes de instalar o actualizar. Reutilizar Deployments, Services, volúmenes y controladores existentes de litek8s mediante un instalador con permisos independientes y acotados. Mantener intactos los permisos del ejecutor de Jobs.

Probar salud, migración de datos y restauración antes de cambiar de versión. Revertir solo a estados compatibles. Al retirar, detener nuevas llamadas, conciliar trabajo pendiente, revocar identidades y rutas y luego conservar o borrar datos según la política. Las aplicaciones existentes pueden registrarse sin ceder el control de su ciclo de vida.

### Acceso a instalaciones de Helm

Aplicar [las reglas de acceso](17-actor-extensions.md#instalaciones-directas-con-helm) **antes de que los datos lleguen al servicio de actores**. Mantener al coordinador sin credenciales de Kubernetes y limitar los permisos del ejecutor sobre Jobs a espacios dedicados. Reservar esos espacios para las cargas del ejecutor. Nunca entregar a la extensión el inventario del clúster ni un flujo de todo un espacio de nombres mixto para filtrarlo después.

1. El administrador del clúster selecciona la instalación desde el clúster. Vincular la concesión a los UID de clúster y espacio de nombres, nombre de la versión de Helm, identidad verificada de la instalación, inquilino destinatario, nivel de acceso y revisión de la concesión. El nombre del chart o de la versión por sí solo no identifica una reinstalación. Denegar el acceso si no se puede demostrar continuidad. Registrar concesiones y retiradas en la auditoría del clúster.
2. Usar el adaptador opcional de ciclo de vida bajo control del operador para devolver solo campos de estado aprobados. Mantener el [almacenamiento de Helm](https://helm.sh/docs/topics/advanced/#storage-backends) del lado del clúster. Los registros pueden contener valores sensibles. Ningún nivel de acceso proporciona a los componentes de actores credenciales para leer Secrets, ConfigMaps ni la base de datos de Helm.
3. Para control total, volver a comprobar la concesión y la revisión esperada de la instalación al enviar la operación. Coordinar el traspaso desde cualquier reconciliador existente. Verificar los recursos afectados y los [ganchos](https://helm.sh/docs/topics/charts_hooks/) antes de cada cambio. Rechazar efectos fuera de ámbito, incluidos recursos compartidos o de todo el clúster. Las [reglas RBAC por nombre](https://kubernetes.io/docs/reference/access-authn-authz/rbac/#referring-to-resources) por sí solas no limitan la creación de recursos de nivel superior. Rechazar la operación si el adaptador no puede imponer el límite.

## Qué reutilizaremos

| Dependencia | Ubicación y motivo |
| --- | --- |
| [Tokio, Hyper, Serde y rustls](../../../Cargo.toml) · Rust | Enlazar una sola pila de HTTP asíncrono, serialización y TLS con las mismas bibliotecas que litek8s. Usar certificados de cliente locales con registro verificado y tokens de carga proyectados de corta duración. Comprobar el grupo TLS negociado en cada salto. |
| [Verificación de clientes con rustls](https://docs.rs/rustls/latest/rustls/server/struct.WebPkiClientVerifier.html) · Rust | Verificar certificados de cliente con raíces de confianza específicas de actores y asociar cada credencial a una identidad registrada. Excluir de este almacén los certificados de cliente del clúster. Dejar contraseñas, MFA y recuperación de cuentas al proveedor de identidad. |
| [CEL Policy YAML](https://github.com/cel-expr/cel-policy) · Rust | Cargar reglas YAML sobre el [evaluador de expresiones CEL](https://github.com/cel-expr/cel-spec) integrado para titularidad, delegación, elegibilidad de revisores y acciones. Fijar las funciones, tipos y límites de evaluación disponibles. |
| [Cedar](https://docs.rs/cedar-policy/latest/cedar_policy/) · Rust | Usar directamente el paquete Rust `cedar-policy` para validar las políticas con el esquema y decidir permisos. Proporcionar el grafo de entidades verificado. Con ambos motores, volver a comprobar cada padre obligatorio. El coordinador exige los [requisitos de transacción e identidad](17-actor-extensions.md#quién-decide-y-quién-registra-la-decisión). |
| [rusqlite](https://github.com/rusqlite/rusqlite) + SQLite · Rust y C | Integrar una versión corregida de SQLite. Usar un único hilo de escritura, cola acotada y transacciones breves en almacenamiento local persistente y cifrado. Usar [WAL](https://sqlite.org/wal.html) y [`synchronous=FULL`](https://sqlite.org/pragma.html#pragma_synchronous). Verificar sincronización y recuperación en el disco real. Sin sistema de archivos compartido en red. |
| [Ensayo del cliente kube-rs](https://docs.rs/crate/kube/latest/features) · Rust | Activar cliente y compatibilidad con rustls. Usar [observaciones acotadas](https://kube.rs/controllers/optimization/) en el ejecutor. Obtener objetos completos para verificarlos. Evitar una caché global del clúster o una observación por actor. |
| [Agentgateway](https://agentgateway.dev/docs/standalone/latest/) · Rust | Suministrar una escucha del puente con versión fijada, actualizable por separado, y configuración para enrutamiento, TLS, comprobación de identidad y límites de frecuencia. El conector verifica la vinculación de la solicitud y controla el envío. |
| [Funciones existentes de litek8s](../kubernetes-integrations.md) | Reutilizar RBAC, admisión, crun, cuotas, red restringida, DNS, volúmenes locales y [métricas de recursos, registros y alertas](../observability.md). Mantener las decisiones de actores y los límites estrictos de gasto en el coordinador. |

Incluir manifiestos, migraciones, políticas de confianza, comprobación previa e instrucciones de retirada. Comprobar artefactos firmados y procedencia al empaquetar y registrar mediante [Cosign](https://docs.sigstore.dev/cosign/verifying/verify/) o evidencias verificadas equivalentes. Volver a comprobar la confianza antes de activar. Esto no añade un verificador residente. Fijar compilaciones y digests, revisar licencias e incluir los avisos de las dependencias.

### Qué añadir primero

Incluir ambos [evaluadores nativos](17-actor-extensions.md#lenguajes-de-políticas-nativos) en un solo binario. Escribir las políticas iniciales en CEL Policy YAML. Analizar y validar cada revisión una vez y evaluarla con datos vigentes. Comprobar la titularidad, consumir aprobaciones y contabilizar gasto en la misma transacción del diario. Usar las reglas de la pasarela para restringir el tráfico. Si una autoridad externa controla una regla, mantener allí su definición editable.

En despliegues compartidos reutilizar el proveedor de identidad, almacén de secretos y destino de telemetría de la sede. Añadir PostgreSQL administrado si se necesita recuperación gestionada o escritura concurrente. Mantener un único diario autoritativo en cada momento. Comparar las mismas pruebas de adjudicación, presupuesto, revocación y recuperación en ambos motores antes de cambiar. Nunca enviar solicitudes a proveedores dentro de una transacción de base de datos que pueda reintentarse.

### Cuándo firmar artefactos y políticas

Firmar una versión cuando otro sistema deba verificar quién publicó el contenido exacto en el que va a confiar. Usar [Cosign](https://docs.sigstore.dev/cosign/verifying/verify/) o un verificador equivalente al publicar e instalar. La política de confianza de la sede debe definir la clave de firma o el emisor y la identidad de publicación de confianza.

| Cambio | Evidencias exigidas |
| --- | --- |
| Publicar o actualizar una imagen, ejecutable o complemento | El proceso de publicación firma el digest inmutable. Verificar firmante, digest y procedencia de compilación antes de activar. Volver a comprobar los artefactos en caché según la confianza vigente y el [permiso de imagen de la carga](16h-artifact-trust.md). |
| Incluir políticas de CEL Policy YAML y Cedar en la imagen del coordinador | La firma de la imagen cubre el contenido empaquetado. No se necesita otra firma mientras ese contenido sea inmutable y comparta la autoridad de publicación. |
| Distribuir políticas por separado mediante GitOps, un registro o un paquete sin conexión | Firmar juntos el contenido de la política, el tipo de comprobación, la autoridad, el formato, el esquema y la versión. Verificar el publicador de políticas esperado, el ámbito de destino y el digest aprobado. Rechazar un paquete sustituido o una revisión firmada obsoleta. Exigir un cambio aprobado por separado para revertir. |
| Editar una regla por la API autenticada de actores, conceder acceso o aprobar una solicitud | Aplicar las [reglas de gobernanza](17-actor-extensions.md#gobernar-los-cambios-de-autoridad). Registrar identidad, cambio exacto, revisión y evidencias de aprobación en el diario. No llamar a Cosign en cada solicitud. Firmar la exportación posterior si otra sede va a confiar en ella. |

Una firma válida acredita origen e integridad. La sede sigue decidiendo si activa la versión y el coordinador sigue autorizando cada operación. Las claves de acceso y tokens de Rauthy son independientes de las claves de firma de versiones y políticas.

## Funciones que pueden compartir los procesos existentes

Activar cada módulo tras validar sus [controles y protocolos](17b-actor-evidence.md#perfiles-de-protocolo-y-contabilidad). Pueden compartir los procesos actuales dentro del mismo dominio de confianza. Medir el coste adicional de cada uno.

- **Ejecución de herramientas MCP y A2A.** Validar la ejecución de herramientas por separado de la gestión. Traducir mensajes A2A a tareas y bandeja del coordinador. Volver a comprobar argumentos, llamadas de retorno, artefactos y derechos delegados. HTTP y MCP usan el mismo conector e identificador de operación.
- **Modelos.** Añadir un adaptador de proveedor al conector. Enrutar por la misma pasarela. Fijar alias de modelo, sesión, ámbito de caché, frecuencia, precio y cargo máximo antes del envío. Liquidar consumo de entrada, salida, razonamiento y caché según evidencias del proveedor. Bloquear reintentos y sustituciones no aprobados. Los [presupuestos por clave de Agentgateway](https://agentgateway.dev/docs/standalone/latest/documentation/llm/cost-controls/budget-limits/) se cobran tras la respuesta. Una solicitud puede superar el límite o carecer de datos de uso. Reservar el máximo contra los límites compartidos antes del envío y mantener las reservas de cargos inciertos.

**Cargas bajo demanda.** Mantener el [harness del agente y las herramientas de compilación](17d-agent-environments.md) en imágenes de carga independientes fuera de los cuatro servicios residentes. El ejecutor entrega el mismo plan a cada proceso, que lo traduce a su configuración nativa. No se requiere motor de políticas, proxy ni servicio residente por harness.

## Integraciones opcionales

Seguir el [modelo de integraciones de Kubernetes](../kubernetes-integrations.md). Elegir un proveedor por dato o punto de control. Preferir un destino existente y validado. Declarar solo los cambios en el bloque `integrations` del archivo de actores. Ningún proveedor externo de esta tabla se inicia por defecto.

| Opción propuesta y necesidad | Por defecto | Integración opcional y coste operativo |
| --- | --- | --- |
| `humanIdentity` · Acceso por directorio | Registro local, certificados de cliente y grupos | Usar el emisor OIDC de la sede mediante [openidconnect](https://docs.rs/openidconnect/latest/openidconnect/). Al añadir un nuevo emisor autoalojado, usar [Rauthy](#almacenamiento-del-proveedor-de-identidad) por defecto. Verificar sujetos estables y retirada de grupos. |
| `workloadIdentity` · Identidad de cargas entre clústeres | Token proyectado y UID del Pod observado | Servidor y agentes de nodo de [SPIRE](https://github.com/spiffe/spire). Cotejar la atestación con el intento vigente. |
| `relationships` · Grafo de relaciones compartido | Comprobaciones locales de padres y grupos | Servicio y almacén de [SpiceDB](https://github.com/authzed/spicedb). Exigir una revisión suficientemente reciente tras revocar. |
| `policy` · Quién decide cada permiso | CEL Policy YAML | Elegir Cedar nativo o asignar comprobaciones concretas a un destino [AuthZEN](https://openid.net/specs/authorization-api-1_0-final.html) o a un adaptador nativo validado como [OPA](https://www.openpolicyagent.org/docs/rest-api). El proveedor de identidad también puede ofrecer este servicio. [Ejemplo](#asignación-de-comprobaciones-de-política). |
| `secrets` · Secretos dinámicos del proveedor | Credencial acotada montada solo en el conector | Servicio [OpenBao](https://github.com/openbao/openbao) y custodia para recuperación. Usar [grupos de control](https://openbao.org/docs/concepts/control-groups/) para autorizar de forma independiente la entrega de secretos cuando haga falta. La escritura en inventario sigue exigiendo autorización propia. |
| `telemetry` · Monitorización central | Cronología, contadores, alertas locales y exportación de evidencias firmadas | Enviar datos depurados por [OTLP](https://docs.rs/opentelemetry-otlp/latest/opentelemetry_otlp/) al sistema existente. Añadir [OpenTelemetry Collector](https://opentelemetry.io/docs/collector/) compartido para filtrar o distribuir a varios destinos. Acotar colas. Mantener las evidencias de auditoría bajo custodia independiente. |
| `journal` · Escritores simultáneos o recuperación gestionada | SQLite con un escritor | [PostgreSQL](https://www.postgresql.org/docs/current/transaction-iso.html) administrado mediante [tokio-postgres](https://docs.rs/tokio-postgres/latest/tokio_postgres/) con TLS verificado. Demostrar adjudicación única y control del presupuesto compartido durante reintentos y conmutación por fallo. |
| `isolation` · Cargas sin confianza | Rechazar su ejecución | Comparar [Kata Containers](https://github.com/kata-containers/kata-containers) con el [diseño de VM integrada](15-bundled-microvm-pods.md). Presupuestar una VM por intento. Exigir aislamiento, control de red y retirada verificados en el nodo real. |
| `harness` · Ciclo de modelo y herramientas | Goose para entornos de agentes nuevos una vez validado. La prueba de inventario no requiere harness. | Registrar [revisiones de proceso aprobadas](17e-harness-adapters.md#cambiar-el-valor-predeterminado). Ejecutar solo la imagen elegida durante cada intento. Medir el proceso completo y su entorno de ejecución. |

### Almacenamiento del proveedor de identidad

Exigir compatibilidad nativa con PostgreSQL externo, incluso administrado, a los proveedores de identidad autoalojados que recomendemos. Un proveedor ligero también debería funcionar con almacenamiento integrado. Las sedes que ya tengan emisor solo necesitan validar su interfaz de identidad. Configurar el almacenamiento en el despliegue del proveedor. Cambiarlo debe dejar intactos el diario de actores y el almacenamiento de Kubernetes.

- **[Rauthy](https://sebadob.github.io/rauthy/) (Rust)** es la opción predeterminada para nuevas instalaciones de OIDC autoalojado. Admite contraseñas, claves de acceso y [clientes de servicio](https://sebadob.github.io/rauthy/work/oidc_basics.html). Empezar con un contenedor independiente de Rauthy con Hiqlite integrado o conectarlo a PostgreSQL administrado. Medir sus recursos por separado de los del coordinador. Su [herramienta de migración](https://sebadob.github.io/rauthy/config/db_migration.html) sobrescribe el destino en cada arranque hasta retirar la opción de migración.
- **[Pocket ID](https://pocket-id.org/docs/setup/database) (Go)** sigue siendo una opción para iniciar sesión solo con claves de acceso. Usar SQLite local para una réplica o PostgreSQL para una o más réplicas. Con PostgreSQL, incluir los archivos subidos en el plan de respaldo y conservar una copia separada de la clave de cifrado. Su [procedimiento de importación](https://pocket-id.org/docs/setup/backups) es experimental y sustituye los datos de destino.
- **[Keycloak](https://www.keycloak.org/server/db)** también admite MySQL, MariaDB, SQL Server y Oracle. Comprobar qué versiones del motor admite el proveedor antes de aprovisionar.

El proveedor y el coordinador pueden compartir una instancia de PostgreSQL administrado con bases de datos, [roles restringidos](https://www.postgresql.org/docs/current/ddl-priv.html) y credenciales independientes. Verificar la identidad TLS del servidor. Ninguna aplicación puede leer ni modificar los datos de la otra. Prever una interrupción conjunta y [probar la recuperación por separado](17a-actor-implementation.md#pruebas-de-almacenamiento-de-identidad).

### Correspondencia de identidades

Registrar a las personas mediante emisor y sujeto verificados. Preferir claves de acceso para las personas. Asociar cada cliente confidencial que use `client_credentials` a un servicio o agente estable con una persona titular independiente. Vincular cada ejecución a su propia identidad de carga efímera. Nunca entregar al Job un secreto de cliente reutilizable ni crear una cuenta de directorio por ejecución.

**Rauthy.** Usar código de autorización con PKCE para las personas. Definir los [recursos permitidos](https://sebadob.github.io/rauthy/work/resource_indicators.html) por cliente, dejar `default_aud` vacío y solicitar un solo `resource` por token de acceso. Excluir Kubernetes de los recursos permitidos a los clientes de actores. Validar por separado el [intercambio de tokens con delegación](https://sebadob.github.io/rauthy/work/token_exchange.html). La declaración `act` identifica al solicitante. El coordinador sigue comprobando la delegación vigente, la titularidad, las aprobaciones y los límites según el [contrato de autorización](17-actor-extensions.md#contrato-de-autorización).

**Keycloak.** Asociar un [cliente confidencial con cuenta de servicio](https://www.keycloak.org/docs/latest/server_admin/index.html#_service_accounts) al mismo modelo de actores. En [Keycloak 26.8](https://www.keycloak.org/2026/12/keycloak-as-authorization-server-for-multi-hop-delegation) se admite el intercambio estándar de tokens, las declaraciones de delegación están en versión preliminar y los indicadores de recurso son experimentales. Mantener el despliegue base independiente de funciones preliminares.

El perfil de federación utiliza la misma configuración OIDC para Rauthy y para un emisor existente. Este fragmento propuesto pertenece al sistema de actores.

```json
{
  "profile": "management",
  "integrations": {
    "humanIdentity": {
      "provider": "oidc",
      "configRef": "actor-login",
      "apiAudience": "https://actors.example/v1alpha1",
      "mcpAudience": "https://actors.example/mcp"
    }
  }
}
```

La referencia `actor-login` aporta el emisor, registro de cliente de actores y configuración de confianza. Kubernetes conserva su propio [ID de cliente OIDC](../auth.md) y vinculaciones RBAC. Comprobar antes de instalar si se solapan las audiencias, si las credenciales son independientes y si el proveedor admite la [separación de accesos](17-actor-extensions.md#accesos-separados-incluso-con-inicio-de-sesión-único). Rechazar configuraciones inseguras. Los fallos del proveedor bloquean el trabajo dependiente y preservan la recuperación autorizada de forma independiente.

### Asignación de comprobaciones de política

El catálogo inicial clasifica `parentWarehouseAccess` como `grant` para `inventory.reserve@1`. Aplicar el [esquema del almacén](../../specs/17-warehouse-input.schema.json), que amplía la [entrada común](17-actor-extensions.md#entrada-común-de-las-políticas). Aquí el agente de soporte actúa en nombre de Ana. Esta entrada comprueba al servicio de existencias, uno de los dos padres obligatorios, durante un intento activo.

```json
{
  "version": "v1alpha1",
  "principal": {"type": "service", "id": "service/stock", "warehouses": ["West"]},
  "action": "inventory.reserve@1",
  "resource": {"type": "warehouse", "id": "warehouse/west", "warehouse": "West", "order": "R-17", "revision": 6},
  "context": {
    "tenant": "shop-8",
    "check": "parentWarehouseAccess",
    "caller": "agent/support",
    "initiator": "user/ana",
    "actingFor": {"type": "person", "id": "user/ana"},
    "workload": "pod/p7",
    "arguments": {"sku": "SKU-42", "quantity": 3}
  }
}
```

Repetir cambiando solo `principal` a `{"type":"human","id":"user/ana","warehouses":["West","East"]}`. CEL recibe la lista de nombres de almacenes. Cedar recibe los mismos valores sin orden como conjunto en la entidad de cada padre. El pedido y la revisión identifican la condición previa del destino. Nunca sustituir el identificador verificado del almacén por su nombre.

La política inicial usa `authority: cel` y `format: cel-policy-yaml`.

```yaml
name: parent-warehouse
rule:
  variables:
    - name: allowed
      expression: "principal.warehouses"
  match:
    - condition: "resource.warehouse in variables.allowed"
      output: "true"
    - output: "false"
```

Las salidas entre comillas son expresiones CEL que devuelven valores booleanos. La última entrada deniega el acceso cuando el almacén no figura en la lista. Para la misma comprobación, `format: cel-expression` admite esta forma abreviada.

```cel
resource.warehouse in principal.warehouses
```

Para usar Cedar, seleccionar `authority: cedar` con `format: cedar-text` para la política siguiente o `format: cedar-json` para el [conjunto de políticas JSON](https://docs.rs/cedar-policy/latest/cedar_policy/struct.PolicySet.html#method.from_json_value) equivalente. Representar al padre como entidad principal con un conjunto de nombres de almacenes y al destino como entidad de recurso. Limitar este conjunto de políticas a la comprobación indicada para `inventory.reserve@1`.

```cedar
permit (principal, action == Action::"inventory.reserve@1", resource)
when { principal.warehouses.contains(resource.warehouse) };
```

Ambos padres tienen acceso a Oeste. Para Este (`warehouse/east`), solo Ana lo tiene. La comprobación del servicio de existencias devuelve `{"decision":"deny","reason":"missing_grant"}`. Si falta la lista verificada de almacenes, devuelve `unavailable` con `invalid_input`. Una `restriction` independiente que prohíbe reservar en Oeste devuelve `deny` con `prohibited` aunque ambos padres tengan acceso. Solo la primera denegación puede dar lugar a una [solicitud de patrocinio independiente](17-actor-extensions.md#decisión-y-motivo).

El siguiente fragmento cambia dos asignaciones. AuthZEN decide el permiso propio de Ana y Cedar decide si puede delegarlo. Las demás comprobaciones, incluido el permiso del agente, siguen en CEL Policy YAML. Cada `configRef` local identifica una entrada revisada del catálogo con el formato, la fuente y el esquema.

```json
{
  "integrations": {
    "policy": {
      "catalogRef": "shop-policy-v1",
      "assignments": [
        {
          "tenant": "shop-8",
          "subjectType": "human",
          "action": "inventory.reserve@1",
          "resourceType": "warehouse",
          "check": "representedSubjectMayPerform",
          "authority": "authzen",
          "configRef": "company-inventory"
        },
        {
          "tenant": "shop-8",
          "subjectType": "human",
          "action": "inventory.reserve@1",
          "resourceType": "warehouse",
          "check": "representedSubjectMayDelegate",
          "authority": "cedar",
          "configRef": "shop-delegation-v1"
        }
      ]
    }
  }
}
```

Resolver todas las asignaciones antes de activar. El proveedor recibe el sujeto verificado, la acción, el recurso exacto y el contexto exigido, incluidos SKU, cantidad e inquilino. Enviar solo los campos necesarios para esta comprobación. Mantener la credencial de servicio de `company-inventory` separada de las credenciales del solicitante. La asignación cubre todos los almacenes del inquilino. Una denegación para Este es definitiva para esa comprobación.

Una asignación externa completa puede dejar ambos evaluadores locales sin comprobaciones. Activar los cambios de asignación según la política vigente, registrar la revisión y volver a comprobar el trabajo pendiente. Una ejecución de comparación puede registrar diferencias sin afectar a las decisiones reales.

## Primera prueba de sustitución

1. Sustituir una fuente de permisos de padres en la [prueba de sede](17a-actor-implementation.md#hitos-y-criterios-de-integración) por un servicio HTTP simulado. Mantener activas todas las demás comprobaciones con su autoridad asignada. Para `inventory.reserve@1` Ana puede usar Oeste y Este. El servicio padre solo puede usar Oeste. Se espera `allow` para Oeste, `deny` para Este por la vía ordinaria y `unavailable` si faltan evidencias. Un permiso aún exige revisión. Para Este, probar tanto la ausencia verificada de permiso (`missing_grant`) como una denegación sin más datos (`unclassified_denial`). Solo la primera puede dar lugar a una solicitud de patrocinio aparte.
2. Ejecutar los [52 casos](../../specs/17-actor-cases.json) con dos inquilinos sintéticos. Comparar decisiones, efectos, retenciones y liquidación. Probar tiempo de espera agotado, falta de resultado, pertenencia obsoleta y revocación después de aprobar. Un adaptador en evaluación paralela no puede enviar, aprobar ni cobrar.
3. Antes de habilitar una integración real, registrar versión, titular humano, permisos, variación de recursos medida, comportamiento ante fallos y reversión. Retirar las autorizaciones anteriores antes del cambio. Conciliar los efectos pendientes antes de reabrir.

La [prueba ARM64](../spec16-core.md) cubrió tráfico sintético con Agentgateway 1.8.1. Sus mediciones de procesos excluían la pasarela. Validar la transmisión de identidad y la escritura por separado. Comparar una escucha directa en Rust solo como alternativa controlada con los [mismos límites](17a-actor-implementation.md#objetivos-técnicos-propuestos). Mantener una única escucha activa y exigir comprobaciones equivalentes de identidad, frecuencia, revocación y evasión.
