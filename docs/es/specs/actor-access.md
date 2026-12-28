# ¿Quién puede actuar, en nombre de quién y a qué coste?

**Borrador para debatir · 27 de diciembre de 2026** · [Límites del proyecto](16-production-and-agents.md) · [Inglés](../../specs/actor-access.md)

Este debate aporta los casos de uso y las alternativas de la [especificación 17](17-actor-extensions.md). El [plan de implementación](17a-actor-implementation.md) recoge la primera versión y las pruebas de aceptación. La [revisión de evidencias](17b-actor-evidence.md) separa los estándares publicados de los borradores y los resultados de investigación.

Ofrecer a las personas, las aplicaciones SaaS y los agentes de IA la misma forma de **proponer una operación, consultar sus límites, solicitar acceso e inspeccionar el resultado**. Mantener sus identidades separadas. Un operador debe poder detener una operación, una delegación o la actividad de todo un inquilino y distinguir los efectos evitados, los completados y los que siguen sin confirmarse.

**Todo servicio SaaS y todo agente debe tener como responsable último a una persona identificada y verificada.** Esto incluye a los actores de grupo, los servicios programados y los agentes creados por otros agentes. Ningún grupo, rol, cuenta compartida, carga de trabajo ni aprobación automática puede satisfacer ni anular este requisito.

**Por defecto, un actor padre solo puede conceder a un hijo los permisos que posee en ese momento y que puede delegar.** La titularidad por sí sola no da acceso. El hijo empieza sin permisos. Todo acceso que exceda la autoridad de un padre restrictivo requiere autorización independiente y debe ser visible.

## Partir de una operación de negocio

Ana pide a un agente de soporte que reserve tres unidades de SKU-42 para el pedido R-17. Mira, responsable de Soporte, es la titular del agente. Ana es su actor padre para esta tarea. Puede delegar la consulta de existencias, el uso de un modelo con presupuesto limitado y el derecho a reservar con la aprobación del responsable de almacén. Concede solo lo necesario para este Job. La delegación conserva el requisito de aprobación.

1. **Inspeccionar.** Antes de empezar, mostrar a Ana la identidad efectiva, el aislamiento, los datos permitidos, los destinos, el modelo, el gasto máximo, la caducidad y quién puede intervenir. Una simulación indica qué controles faltan sin hacer llamadas externas.
2. **Preguntar.** El agente pregunta qué almacén usar. Ana responde «Oeste». La respuesta rellena un campo sin conceder permisos. El servicio de inventario identifica el pedido, el inquilino, el artículo, el almacén y la versión actual.
3. **Revisar.** El responsable ve el cambio real, el solicitante, el agente ejecutor, la cuenta afectada, la cantidad, los límites, la caducidad y si es reversible. Cambiar Oeste por Este o tres unidades por cuatro invalida la revisión. El resumen del modelo aporta contexto opcional.
4. **Ejecutar.** La pasarela verifica al solicitante. Un único conector de confianza pide al coordinador que vuelva a comprobar el intento, reserve capacidad y registre el permiso de envío. El servicio de inventario comprueba versión del pedido y existencias en la misma transacción que la escritura. La primera acción HTTP y cualquier herramienta MCP posterior deben llegar a esa misma comprobación de negocio.
5. **Rendir cuentas.** Mostrar el comprobante, el coste medido y los permisos restantes. Si se pierde la respuesta, consultar la operación original. Indicar «resultado desconocido» y mantener la retención hasta conciliarla. Un segundo clic nunca debe crear otra reserva.

El servicio de inventario tiene su propia persona responsable. Puede recibir la solicitud directamente de Ana o de un servicio programado de reposición. Este último identifica a su responsable humano y presenta su mandato sin simular una sesión humana.

## Qué existe en esta copia del repositorio

| Punto de partida | Límite |
| --- | --- |
| [Autenticación y RBAC](../auth.md), [auditoría de la API](../audit.md), [métricas, registros y alertas](../observability.md) | Kubernetes puede decidir quién crea un Job. La aplicación de inventario decide quién puede reservar un artículo concreto. La auditoría de la API por sí sola no muestra el resultado del proveedor. |
| [Ejecuciones de agentes](../agents.md) y [pruebas](../../../src/agent_runs/tests.rs) | La simulación local ensaya aprobaciones, presupuestos, reintentos y respuestas perdidas. Un Job real de tipo `trusted-oci` usa la red normal por defecto y [rechaza los espacios de nombres aislados o sin confianza](../../../src/agent_runs/live.rs). Una ServiceAccount dedicada por sí sola no restringe la salida. |
| [Titularidad actual de las ejecuciones](../../../src/agent_runs/mod.rs) | El registro local guarda la identidad de Kubernetes que inicia la ejecución. La simulación excluye los nombres de usuario de ServiceAccount de la aprobación humana. Ninguna de estas comprobaciones acredita la titularidad de un servicio o agente por parte de una persona verificada. |
| [Salida restringida](../../../src/kube/egress.rs) y [prueba de pasarela compartida](../../../bench/node/shared-gateway.py) | La ruta opcional usa un servidor, la red IPv4 integrada y crun. El Job de confianza puede proyectar un token de 600 segundos para `litek8s.dev/agentgateway`. Se probó con tráfico sintético HTTP, MCP y de chat. Comprobar el intento activo por separado de la validez del token. |
| [Registro de validación](../spec16-qualification.md) y [plan de VM](15-bundled-microvm-pods.md) | Siguen pendientes la contabilidad duradera del proveedor, la recuperación de efectos externos y los controles en la interfaz de red de una VM sin confianza. Rechazar el aislamiento no disponible. |

Lo que sigue es una propuesta. Conservar los valores actuales de los clústeres. Ofrecer un perfil opcional con versiones fijadas, una configuración, una comprobación previa y un procedimiento de retirada. Las funciones desactivadas deben prescindir de observadores, temporizadores y servicios residentes adicionales.

### Qué configuraría un operador

Elegir una persona responsable, perfil de carga, actores padre, quién puede usar la carga, límites de datos, acciones permitidas, presupuesto y regla de aprobación. Generar recursos ordinarios de Kubernetes y una comparación de políticas que se pueda revisar. Mostrar qué componente aplica cada límite y bloquear la activación si falta alguno.

- **Aplicación SaaS.** Empezar con acceso privado, identidad de servicio, contenedor restringido, cuota de recursos, comprobaciones de salud y políticas de reversión y copias de seguridad. Exponer rutas concretas de forma explícita con un [nivel de integración verificado](17c-actor-components.md#niveles-de-integración-saas). Aplicar límites de datos y gasto por inquilino incluso si comparten un despliegue.
- **Tarea de agente.** Simular por defecto. Para ejecuciones de confianza, crear un Job limitado sin credenciales generales del clúster. Tratar la ejecución de código arbitrario como una carga sin confianza aunque la imagen del ejecutor esté firmada. Exigir una microVM dedicada para ese riesgo, también en complementos de SaaS.
- **Acceso humano.** Mostrar por defecto los permisos efectivos y las solicitudes de cada persona. Ofrecer acceso temporal a un recurso concreto. Por ejemplo, permitir que un técnico consulte registros censurados de un despliegue sin acceso a la consola, a Secrets ni a la exportación masiva. Aplicarlo en el recurso o en un proxy obligatorio y retirar antes los accesos paralelos más amplios.

## Mapa de componentes

Consultar la [especificación 17c](17c-actor-components.md) para ver qué incluye el ejecutable Rust, qué procesos se ejecutan y cuándo añadir un proveedor.

Las 16 responsabilidades siguientes son interfaces. Empezar con un contenedor coordinador de `litek8s-actors` que sirve su propia API y MCP con [reglas de acceso independientes](17-actor-extensions.md#accesos-separados-incluso-con-inicio-de-sesión-único). No necesita credenciales de la API de Kubernetes. La ejecución protegida añade Pods separados de ejecutor y conector de la misma imagen y una pasarela compartida. Mantener en litek8s la admisión, planificación, identidad de los Pods, control del host y limpieza. Mantener los datos de modelos y secretos de proveedores fuera del servidor API de Kubernetes.

| Responsabilidad | Opción predeterminada propuesta | Interfaz de sustitución |
| --- | --- | --- |
| Directorio de inquilinos y actores | Asociar el emisor de confianza y el sujeto estable a un inquilino y tipo de actor. Registrar por separado la persona titular, los mandatos de grupo y las relaciones con los actores padre mediante identificadores estables y revisiones. Vincular despliegues y ejecuciones por UID. | Sincronización de directorios, SCIM o grafo de identidades empresarial |
| Autenticación | Registro local y certificados de cliente para personas, tokens breves de ServiceAccount vinculados a las cargas | Emisor externo, webhook de autenticación o [API de cargas de SPIFFE](https://spiffe.io/docs/latest/spiffe-specs/spiffe_workload_api/) |
| Delegación y credenciales | El coordinador registra aceptación de titularidad, concesiones, origen y límites restantes. La autoridad asignada comprueba la delegación por separado del uso. Solo el conector recibe la credencial del proveedor. | Intercambio de tokens OAuth, federación de cargas o intermediario de credenciales |
| Autorización | RBAC y admisión de Kubernetes para el clúster. [CEL Policy YAML por defecto, Cedar o una autoridad externa por permiso](17-actor-extensions.md#asignar-una-sola-autoridad-a-cada-comprobación). Las aplicaciones comprueban titularidad de objetos y reglas de negocio. | Adaptador de [AuthZEN Authorization API 1.0](https://openid.net/specs/authorization-api-1_0-final.html) para un motor de políticas o relaciones |
| Catálogo y confianza | Acciones aprobadas por el administrador con esquemas, efectos, clases de datos, audiencias, precios, responsables y versiones | OpenAPI, descubrimiento MCP, fichas de agente A2A y registros de modelos como fuentes para revisión |
| Solicitudes y aprobaciones | Bandeja persistente con comprobación de roles, plazos, motivos, escalado e historial de decisiones | Integraciones de incidencias, chat o flujos con notificaciones de retorno autenticadas |
| Registro de operaciones | Un almacén transaccional para concesiones, intentos, aprobaciones, reservas, comprobantes y eventos pendientes. Empezar con SQLite en un host. | Base de datos transaccional para réplicas simultáneas o motor externo con garantías equivalentes |
| Ciclo de vida de las cargas | Deployments y Services para SaaS, Jobs acotados para tareas de confianza y espacio de trabajo nuevo por intento | Proveedores CRI y RuntimeClass. Exigir una microVM dedicada y validada para código sin confianza. |
| Cadena de suministro, claves y almacenamiento | Verificar digest, firmante y procedencia de la imagen. Usar Secrets cifrados, volúmenes con acceso limitado y artefactos versionados. | [Procedencia SLSA](https://slsa.dev/spec/v1.2/build-track-basics), [OpenBao o secretos externos](16l-secrets-registry.md), KMS, CSI y almacenes de objetos |
| Red | Entrada privada, salida limitada por el host a pasarelas aprobadas y DNS restringido para cargas protegidas | Adaptadores de entrada, CNI o malla que superen las mismas pruebas de aislamiento |
| Tráfico de API, MCP y modelos | Una instancia compartida de [Agentgateway](https://agentgateway.dev/docs/standalone/latest/) con conector HTTP privado. Validar MCP y modelos por separado. | Separar por protocolo, inquilino o dominio de confianza. Un adaptador puede traducir las peticiones de clientes antiguos. |
| Comunicación entre actores | Tareas, mensajes y referencias a artefactos persistentes con control de acceso en cada operación | [A2A](https://a2a-protocol.org/latest/specification/) para agentes remotos, API autenticadas o colas para servicios y bandeja para personas |
| Datos y memoria | Efímeros por defecto. Etiquetar origen, lectores, destinos permitidos y retención. | Almacenes de documentos, vectores, sesiones y artefactos por inquilino |
| Coste y capacidad | Registro compartido de reservas de gasto y consumo de proveedores. Solicitudes, límites, cuotas y plazos locales de recursos. | Servicio externo de cuotas y exportación de facturación [FOCUS](https://focus.finops.org/what-is-focus/) |
| Auditoría y operaciones | Registro de decisiones de solo adición, auditoría de Kubernetes, registros, métricas y alertas integrados | Archivo independiente de evidencias, colector OpenTelemetry, SIEM y sistemas de facturación |
| Gestión | API de actores versionada, herramientas MCP acotadas y CLI ligera opcional. Mantener las aprobaciones reservadas a personas en una sesión autenticada independiente. Sin herramientas de administración del clúster. | Portales de desarrollo, paneles y clientes MCP con los permisos del solicitante |

### ¿Qué llamadas requieren una decisión central?

- **Lecturas ordinarias.** Permitir que el servicio aplique localmente una concesión breve y acotada cuando la política admita ese retraso de revocación. Evitar consultar al motor de flujos al cargar cada página.
- **Operaciones sensibles, de pago o que cambian el estado.** El conector necesita una decisión vigente del coordinador. Solo el coordinador puede consumir la aprobación, reservar presupuesto y emitir permiso de envío. Si vence el plazo tras emitirlo, el resultado queda sin determinar hasta conciliarlo.
- **Notificaciones y análisis.** Entregar los eventos confirmados de forma asíncrona con identificadores estables. Los suscriptores eliminan duplicados y reanudan desde un cursor. Un panel con retraso no puede conceder acceso ni controlar un tope estricto.

Usar una pasarela compartida por dominio de confianza. Separar las pasarelas si los inquilinos necesitan claves independientes, dominios de fallo distintos o residencia específica de datos. Si un proveedor solo admite una clave de API con permisos amplios, exponer una acción de negocio limitada mediante un conector de confianza. Indicar que los controles terminan en el conector. Si los solicitantes pueden evitarlo o el conector no puede acotar el efecto, rechazar esa operación protegida.

## Hacer explícita la autoridad

Usar un **actor** estable para cada persona, servicio o definición de agente. Distinguir **iniciador**, **sujeto representado**, **solicitante actual**, **carga ejecutora** y **responsable de la aprobación**. El nombre del modelo, el identificador de sesión, el correo o una cabecera del solicitante no prueban esas identidades. Un Pod SaaS duradero puede atender a varios inquilinos. Verificar el inquilino y los derechos sobre el objeto del usuario final en cada solicitud, también al pasar por una cola o tarea en segundo plano.

| Cobertura del proveedor existente | Cómo completarla |
| --- | --- |
| Solo inicio de sesión humano | Vincular el acceso verificado a una persona. Si el emisor no genera tokens de acceso a la API de actores o MCP, usar certificados de cliente de actores inscritos por separado y con vigencia acotada. Exigir pruebas recientes para revisiones sensibles. Registrar agentes y servicios localmente y autenticar las cargas por separado. El catálogo inicial usa CEL Policy YAML para todos los permisos. |
| Personas con grupos o roles | Asociar las declaraciones admitidas a datos del inquilino para CEL o Cedar. Actualizar la pertenencia dentro del plazo de revocación de la sede. Mantener las credenciales personales fuera de los Jobs. |
| Identidades humanas y de máquinas | Asociar cada credencial de servicio a un actor diferenciado. Verificar la ejecución activa de forma independiente. Todas las comprobaciones pueden seguir ejecutándose localmente. |
| Acceso detallado solo para personas | Consultar al proveedor externo los derechos exactos de la persona sobre el recurso. Usar políticas locales para permisos de agentes y reglas de delegación o revisión no cubiertas. Nunca presentar al agente como su titular. |
| Solo cargas | Conservar la autenticación de las cargas. Verificar a titulares y revisores mediante una fuente independiente de identidades humanas. Bloquear la activación hasta que una persona acepte la titularidad. |
| Solo autorización | Autenticar localmente, traducir identificadores estables y consultar al motor remoto sobre sujeto, acción, recurso y contexto. Conservar los límites locales y la comprobación final de la aplicación. |
| Identidad y autorización completas | El proveedor puede decidir todos los permisos configurables. El coordinador sigue verificando la titularidad humana, los límites de los padres, la delegación efectiva, las aprobaciones, el vínculo a la carga y los presupuestos, y registra las evidencias. |

Usar las [buenas prácticas de seguridad de OAuth](https://www.rfc-editor.org/rfc/rfc9700.html), el [intercambio de tokens](https://www.rfc-editor.org/rfc/rfc8693.html) y las [solicitudes de autorización detalladas](https://www.rfc-editor.org/rfc/rfc9396.html) cuando estén disponibles. Restringir audiencias y vincular tokens al emisor de la petición cuando sea posible. Validar la cadena de concesiones al emitirla y al usarla. Los datos de actores anteriores ayudan a atribuir acciones sin demostrar permisos vigentes. Consumir [eventos de revocación CAEP](https://openid.net/specs/openid-caep-1_0-final.html) cuando estén disponibles y limitar el acceso obsoleto con autorizaciones de corta duración.

### Titularidad humana y mandatos de grupo

Designar **una persona como titular principal** de cada servicio o agente para que quede claro quién responde de las revisiones de acceso, los incidentes y la retirada. Verificar a la persona mediante una fuente de identidad de confianza y registrar su aceptación con su propia cuenta. Guardar una referencia estable de identidad, el alcance, la fecha de entrada en vigor y la revisión de titularidad. Exigir una asignación vigente al registrar, activar y renovar. La persona no necesita mantener la sesión abierta.

Para los hijos creados automáticamente, una persona puede aceptar de antemano la responsabilidad sobre una clase acotada de hijos. Registrar a esa persona en cada hijo y rechazar la creación fuera del alcance aceptado. En una integración SaaS externa, identificar a la persona responsable de su uso en este inquilino.

Designar en cada grupo que dirige trabajo, desde la organización hasta el equipo, a una persona responsable o a otra persona en quien delegue. Para un actor de grupo, proponer como titular a la persona responsable de ese grupo. La persona delegada puede aceptar la titularidad mediante un traspaso explícito. Incluso con grupos anidados o varios padres, identificar a una persona concreta. El [campo de responsable de SCIM](https://www.rfc-editor.org/rfc/rfc7643.html#section-4.3) del directorio puede sugerir a un candidato. Un cambio de jerarquía por sí solo no transfiere la titularidad.

| Uso del agente de Soporte | Autoridad para esta operación | Titular humana |
| --- | --- | --- |
| Ana inicia una tarea personal | Delegación de Ana, limitada por los permisos del agente | Mira |
| Ben inicia su propia tarea mediante el acceso del grupo | Delegación de Ben, con sus propios datos y límites | Mira |
| El agente prepara el informe semanal de inventario de Soporte | Mandato independiente para consultar existencias de Oeste y publicar en el espacio de Soporte | Mira |

En el tercer caso el agente **actúa en nombre de Soporte**. Exigir una concesión explícita de un padre autorizado y registrar grupo, desencadenantes permitidos, acciones, datos, destinatarios, presupuesto y caducidad. Usar las credenciales propias del agente. Nunca sumar los permisos de los miembros ni usar la sesión de Mira. Un miembro necesita permisos independientes para iniciar una operación de grupo o leer sus resultados. Una solicitud personal denegada no puede pasar a usar la autoridad del grupo. Mostrar por separado al grupo representado, al iniciador real, a la persona titular y a quien aprueba.

**Ausencias y sucesión.** Mira puede delegar funciones concretas de supervisión en otra persona verificada durante un plazo definido y seguir siendo responsable. Para cambiar de titular, exigir un traspaso autorizado y la aceptación del sucesor. Cambiar las asignaciones en una sola transacción, conservar al titular anterior en los eventos históricos y validar de nuevo las concesiones, mandatos y aprobaciones afectados. El vencimiento de una delegación no puede transferir la titularidad de forma silenciosa. Se puede aceptar de antemano un [traspaso condicional](17-actor-extensions.md#sucesión-y-agentes-hijos-autónomos). Verificar el desencadenante exacto, la vigencia y el sucesor al transferir.

**Pérdida de titularidad.** Si la persona titular deja el puesto, deja de cumplir los requisitos o no se puede verificar dentro del plazo permitido, suspender a los actores afectados salvo que se confirme atómicamente un traspaso autorizado. Bloquear nuevos trabajos, concesiones y envíos, revocar autorizaciones temporales y detener de forma segura el trabajo activo. Avisar al grupo responsable y a los administradores del inquilino. Mantener controles independientes de contención, conciliación y reasignación. Reanudar solo después de verificar que hay una persona titular activa y volver a autorizar el trabajo. Planificar los traspasos antes de una salida para evitar interrupciones del servicio.

### Actores padre y delegación

Asignar por defecto a cada actor gestionado uno o varios actores padre que limiten sus permisos. Registrar y revisar expresamente los pocos actores sin padre que establecen la autoridad inicial de un inquilino. El requisito de titularidad humana también se aplica en la raíz. Rechazar los ciclos y que un actor sea su propio padre. Crear un hijo, gestionar su ciclo de vida, usar un permiso, delegarlo y aprobar una solicitud son derechos independientes. Ni ser padre ni ser titular autoriza a suplantar identidades o acceder a datos privados.

**Intersecar los límites de todos los padres restrictivos.** Es la [función de padre](17-actor-extensions.md#funciones-de-los-padres) predeterminada. Un padre otorgante puede aportar concesiones acotadas. Un supervisor solo tiene las facultades de supervisión asignadas explícitamente. Un padre autorizado puede emitir una concesión ordinaria dentro del límite común. La política puede exigir la conformidad de otros. Desactivar por defecto la delegación sucesiva. Para las acciones delegadas comprobar los derechos delegables del sujeto representado, cada concesión de origen, las funciones permitidas al hijo, los límites del inquilino y de la plataforma, las restricciones de la carga y la política del recurso. Prevalecen las denegaciones explícitas.

| Ana y un servicio de soporte son los dos actores padre de un agente | Decisión |
| --- | --- |
| Ana puede consultar Oeste y Este. El servicio puede consultar Oeste. Ana puede delegar consultas. | Ana puede conceder una consulta de SKU-42 en Oeste. Este queda fuera del límite común. |
| Ambos pueden reservar existencias. Ana carece de permiso para delegar reservas. | Ana no puede concederlo. El servicio solo puede hacerlo si tiene ese derecho de delegación. |
| El agente puede consultar Oeste y pide transferir la concesión a un ayudante. | Rechazar salvo que la concesión permita expresamente otro paso. El ayudante debe superar las mismas comprobaciones. |
| El servicio pierde el acceso a Oeste. | Bloquear las concesiones dependientes, incluida la del ayudante. Recuperar el acceso del servicio no reactiva las concesiones revocadas. |

Al conceder permisos, mostrar al padre **qué puedo usar, qué puedo delegar y qué recibirá este hijo**. Exigir una fuente de autoridad que cubra toda la operación. Nunca combinar la acción de una concesión con el destino de otra. Comparar objetos, campos, condiciones, audiencias, plazos y límites reales según el esquema de la acción, como explica [RFC 9396 §6.1](https://www.rfc-editor.org/rfc/rfc9396.html#section-6.1). Rechazar la concesión ordinaria si no se puede demostrar que respeta esos límites. Mantener los requisitos de aprobación, reducir la profundidad restante de delegación y descontar el consumo de los hijos de los presupuestos compartidos de sus antecesores.

Guardar para cada concesión el emisor, destinatario, concesiones de origen, revisión del conjunto de padres, alcance, restricciones, caducidad y estado de revocación. Volver a comprobar las dependencias al usarla dentro del plazo de revocación permitido. La pérdida de autoridad invalida los accesos derivados a lo largo de la cadena. Los nuevos privilegios del padre nunca amplían las concesiones existentes. El [intercambio de tokens OAuth](https://www.rfc-editor.org/rfc/rfc8693.html#section-2.1) por sí solo no propaga la revocación.

Tratar un cambio de padres como una operación privilegiada. Mostrar antes los descendientes afectados, suspender las concesiones vinculadas al conjunto anterior de padres y exigir nueva autorización. Perder un padre obligatorio nunca debe eliminar sus límites de forma silenciosa. Cuando un supervisor toma el control, se vincula su identidad y se invalida el intento anterior.

### Cuando un hijo necesita más acceso

Si Ana solo puede consultar existencias, puede solicitar una reserva cuando la política permita solicitudes. Preferir que un responsable de almacén autorizado la ejecute con su propia identidad. El agente recibe solo el comprobante permitido. Ni Ana ni el agente adquieren los permisos del responsable.

Si debe ejecutar el agente, permitir una **concesión excepcional** independiente solo cuando lo admita expresamente la política del inquilino. Exigir un patrocinador independiente que pueda realizar la operación y delegarla excepcionalmente en ese hijo. La aprobación ordinaria de una acción no suple permisos ausentes. Vincular la concesión al hijo, la operación, el destino, el motivo, el gasto máximo y un plazo breve. Permitir un solo uso, prohibir la delegación sucesiva y verificar de nuevo al patrocinador antes del envío. Siguen vigentes las denegaciones explícitas, los límites del inquilino, las restricciones de la carga y la política del recurso.

Mostrar **Excede los permisos del padre** antes de activar la concesión y durante su uso en las respuestas de la API y el historial de auditoría. Identificar padres afectados, derechos adicionales, patrocinador, revisor, caducidad y control de revocación. Avisar a los padres y a los sistemas de seguridad al emitirla y al usarla. Registrar denegaciones, caducidad y revocación. Comprobar si los roles directos, grupos y credenciales externas dan acceso adicional al registrarse y tras cada cambio. Señalar discrepancias y bloquear la ejecución protegida hasta retirar el exceso de acceso o cubrirlo con una excepción que se pueda aplicar. [Los permisos RBAC de Kubernetes son aditivos](https://kubernetes.io/docs/reference/access-authn-authz/rbac/#role-and-clusterrole), por lo que los [controles actuales de escalada](../../../src/kube/rbac.rs) por sí solos no pueden mantener el límite vigente de los padres.

### Promoción y degradación entre uso personal y de grupo

Mantener cuatro ajustes independientes para el mismo identificador de actor.

| Ajuste | Pregunta | Ejemplo |
| --- | --- | --- |
| Titularidad humana | ¿Qué persona asume la responsabilidad última? | Mira |
| Actores padre | ¿Quién limita su autoridad para esta tarea? | Ana |
| Alcance de uso | ¿Quién puede descubrirlo o iniciar una ejecución? | Solo Ana, usuarios concretos o el grupo de Soporte |
| Permisos de ejecución | ¿Qué puede hacer para este solicitante? | Consultar existencias en los almacenes a los que tengan acceso tanto el solicitante como el agente |

La **promoción** amplía el alcance de uso. La **degradación** lo reduce. Ofrecer ambas operaciones en la API. Autorizar de forma independiente descubrimiento, uso, consulta de ejecuciones ajenas, edición, uso compartido, delegación y administración. La pertenencia a un grupo por sí sola no otorga titularidad. Para un actor humano, permitir que un grupo solicite su ayuda o aprobación manteniendo el inicio de sesión individual.

1. **Previsualizar el cambio.** Mostrar qué usuarios y grupos ganan o pierden acceso efectivo, otras vías de acceso, datos compartidos, ejecuciones activas, cuotas y quién paga. Exigir permiso para cambiar el uso compartido. Aplicar la regla de revisión configurada a la versión exacta del actor y al cambio de alcance. Registrar el alcance anterior y el nuevo, solicitante, revisor, motivo y hora de entrada en vigor.
2. **Compartir la versión revisada.** Por ejemplo, permitir a los miembros de Soporte iniciar sus propias ejecuciones durante siete días. Vincular la concesión al identificador estable del grupo. Indicar que los nuevos miembros podrán usarlo durante ese plazo. Mantener privados los datos de Ana, incluidas credenciales, conversaciones, memoria, artefactos y aprobaciones. Exigir una concesión aparte para datos compartidos o un presupuesto de equipo. Cambiar los padres o los permisos de ejecución requiere su propia revisión.
3. **Comprobar a cada solicitante.** Vincular cada ejecución a un solicitante verificado y a una concesión de uso versionada. En trabajo delegado comprobar la pertenencia actual al grupo y la delegación del solicitante junto con los límites del actor. Si Ben solo puede consultar Este y el agente solo Oeste, Ben puede iniciarlo pero no puede consultar ninguno de los dos almacenes a través de él. Una tarea programada del equipo requiere un mandato explícito. Una [función de servicio](17-actor-extensions.md#derechos-de-invocación-y-ejecución) exige un permiso de invocación acotado independiente y una concesión de ejecución propia del servicio.
4. **Retirar el acceso.** Al reducir el alcance, caducar la concesión o perder la pertenencia al grupo, bloquear nuevos usos por la vía afectada. Invalidar solo las aprobaciones, las acciones en cola, las concesiones derivadas y las sesiones que dependían de ella. Detener los flujos afectados dentro del plazo de revocación declarado y conciliar el trabajo ya enviado. Conservar la evidencia de auditoría y la titularidad de los datos. Para «solo Ana», eliminar todas las demás vías de uso o indicar que el cambio está incompleto. Volver a compartir requiere nuevas concesiones.

### Separar preguntas, acceso y efectos

| Solicitud | Resultado si se acepta | Ejemplo |
| --- | --- | --- |
| Pregunta | Respuesta tipada de alguien habilitado para responder | Elegir Oeste |
| Acceso | Concesión revocable con alcance, caducidad y límite de usos | Consultar existencias en Oeste durante diez minutos |
| Acción | Una aprobación para una operación inmutable | Reservar tres unidades para R-17 |
| Delegación | Concesión derivada más estrecha con destinatario identificado | Pedir a otro servicio que consulte un SKU |
| Cambio del alcance de uso | Una nueva revisión de quién puede usar el actor | Compartir con Soporte una semana y volver al uso exclusivo de Ana |
| Traspaso de titularidad | Un traspaso aceptado y versionado a una persona verificada | Quien sucede a Mira acepta la responsabilidad del agente de Soporte |
| Intervención de emergencia | Acción temporal con autorización independiente, motivo, notificación y revisión posterior | Detener todas las llamadas salientes del inquilino |

Permitir acciones rutinarias de bajo riesgo dentro de límites explícitos. Usar revisores independientes, cuórum o [autenticación reforzada resistente al phishing](https://pages.nist.gov/800-63-4/sp800-63b/aal/) según el riesgo. Los revisores automáticos pueden comprobar políticas o evidencias. Solo una persona autenticada puede satisfacer un requisito de aprobación humana. Separar solicitante, revisor y administrador de políticas para cambios sensibles. Contar una vez a cada revisor, prohibir la autoaprobación en esos casos y caducar las solicitudes sin respuesta. Una respuesta de chat, una sugerencia de herramienta o `confirm: true` son insuficientes. En el [perfil personal](17-actor-extensions.md#gobernar-los-cambios-de-autoridad), la confirmación explícita del titular solo satisface las comprobaciones que la permiten. Nunca satisface una revisión independiente.

## Contratos entre componentes

Usar un mismo registro de operación versionado en todos los transportes. Enviar referencias a datos sensibles. Obtener los campos de seguridad de fuentes verificadas. Este ejemplo abrevia los identificadores.

```json
{
  "version": 1,
  "tenant": "shop-8",
  "initiator": "user/ana",
  "caller": "agent/support",
  "ownership": {"humanOwner": "user/mira", "revision": 3},
  "actingFor": {"type": "person", "id": "user/ana"},
  "workload": "pod/p7",
  "usageGrant": {"id": "u8", "revision": 2},
  "grant": "g12",
  "parentSetRevision": 4,
  "run": "r9",
  "attempt": "a2",
  "operation": "op41",
  "action": "inventory.reserve@1",
  "target": {"order": "R-17", "revision": 6, "warehouse": "West"},
  "arguments": {"sku": "SKU-42", "quantity": 3},
  "audience": "inventory",
  "policyRevision": 27,
  "budget": "b9",
  "expiresAt": "2026-12-27T18:10:00Z"
}
```

Para el informe semanal, `actingFor` identifica al grupo de Soporte y el registro hace referencia a su mandato y revisión. El iniciador identifica al planificador o a la persona que activó la ejecución. Mira sigue siendo la titular. Obtener estos campos de registros de confianza.

1. **Resolver y decidir.** Traducir la solicitud recibida a la acción del catálogo y sus argumentos canónicos validados, incluidos los valores predeterminados. Verificar la titularidad de Mira, el derecho de Ana a usar el agente (`u8`), la autoridad del agente para reservar (`g12`) y el conjunto actual de padres. Rechazar entradas ambiguas y revisiones obsoletas. Devolver permiso, denegación o estado pendiente con motivo, revisión de política, caducidad y comprobaciones necesarias. La decisión de AuthZEN es booleana. El flujo gestiona las solicitudes pendientes y nunca debe interpretar una denegación como permiso para pedir una excepción.
2. **Vincular y comprobar.** Vincular la intención revisada al titular, conjunto de padres, mandato, concesiones y regla de revisión aplicables. Guardar por separado revisiones exactas y evidencias del revisor. Volver a comprobar dependencias, política actual, aprobaciones, pertenencia e intento antes de enviar. Puede aceptarse un cambio ajeno. Un cambio de autoridad o efecto exige nueva revisión. Un intento de reemplazo puede conciliar un efecto previo sin adquirir permiso para repetirlo.
3. **Reservar y enviar.** Seguir las [reglas de confirmación](17-actor-extensions.md#límite-de-la-transacción). Si se exige confirmación independiente, reservar primero y retener el permiso hasta recibirla y confirmar las comprobaciones finales. El conector verifica la autorización temporal, envía una vez y transmite el identificador estable de operación. Nunca esperar una respuesta de red dentro de una transacción de base de datos.
4. **Conciliar.** Verificar y deduplicar comprobantes. La falta de comprobante no permite liberar una retención. Exigir evidencias definitivas del efecto y del cargo y liquidarlos por separado. Un proveedor puede demostrar ausencia cerrando la operación atómicamente frente a escrituras tardías. La cancelación bloquea futuras emisiones e intenta detener los flujos. La reversión exige una operación autorizada por separado.

Cada adaptador declara versión de interfaz, acciones admitidas, pruebas de identidad, ubicaciones de datos, latencia de revocación, transmisión continua, cancelación, precisión del consumo, límites aplicables, idempotencia y capacidad de consulta. Rechazar rutas sin las propiedades exigidas. Autenticar los adaptadores, aislar sus credenciales y fijar plazos. Comparar un sustituto con decisiones registradas y depuradas de datos sensibles sin ejecutar dos veces. Antes del cambio, dejar terminar las autorizaciones anteriores, migrar registros pendientes y verificar la reversión.

## Una pasarela con distintos puntos de control

Compartir autenticación, enrutamiento, reparto de carga, límites de frecuencia y concurrencia, plazos y telemetría. Separar la identidad entrante de las credenciales de salida. Construir la solicitud al proveedor a partir de campos aprobados. Comprobar de nuevo redirecciones y destinos. Una pasarela no puede controlar una operación que no puede inspeccionar. Para llamadas opacas, por lotes o con varios efectos, exigir un adaptador de aplicación o prohibirlas en perfiles protegidos.

| Ruta | Qué debe entender el adaptador |
| --- | --- |
| HTTP y gRPC | Método, ruta, objeto, campos, tamaño, transmisión continua e idempotencia. Comprobar la titularidad del objeto en el servicio. Un permiso genérico de POST es demasiado amplio. |
| MCP | Filtrar el descubrimiento por permisos. Comprobar identidad del servidor, herramienta, versión del esquema y argumentos al invocar. Controlar por separado lectura de recursos, instrucciones, solicitudes de datos, extensiones y muestreo de versiones anteriores. Tratar descripciones, anotaciones y resultados como datos sin confianza. |
| LLM | Resolver el alias a un proveedor, versión del modelo, región, política de datos, ventana de contexto, herramientas y precio permitidos. Registrar la elección real. Las propuestas de herramientas vuelven a pasar por autorización. |
| A2A | Verificar al interlocutor detrás de la ficha del agente. Autorizar por separado creación de tareas, suscripción, acceso a artefactos, notificaciones de retorno, cancelación y subdelegación. Limitar ramificación, profundidad, tiempo y gasto compartido. |

Fijar las versiones de protocolo en ambos extremos. [MCP 2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28/changelog) tiene un núcleo sin estado y tareas opcionales. Dividir las cachés de descubrimiento según el alcance autorizado. Para MCP sobre HTTP con OAuth aplicar la [autorización HTTP](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization) en cada límite y obtener una credencial independiente por destino. El [servidor stdio local](../../../src/mcp/mod.rs) admite revisiones anteriores. Validarlas por separado. Traducir las esperas de entrada y autenticación de [A2A](https://a2a-protocol.org/latest/specification/) a referencias de la bandeja. Mantener la decisión efectiva en el servicio de flujos.

### Sesiones de modelos y coste

- Ofrecer un alias estable y mostrar la ruta resuelta antes de ejecutar. Separar historial de conversación, sesión del proveedor, clave de caché y vigencia de la autorización. Fijar la sesión activa a una ruta compatible. Al cambiar de modelo, revisar residencia, retención, funciones, precios y consentimiento para transferir el historial. Empezar de cero si el estado es incompatible. Desactivar el cambio silencioso entre dominios de confianza.
- Limitar la reutilización del estado por inquilino, sujeto autorizado, permisos de datos, proveedor, modelo y revisión de herramientas. Comprobar el acceso en cada lectura e invalidarlo tras la revocación. Desactivar por defecto las cachés de respuestas compartidas. Medir la eficacia de la caché sin registrar instrucciones ni razonamiento privado.
- Conservar los campos de consumo del proveedor junto con los datos normalizados de entrada, salida, razonamiento, lecturas y escrituras de caché, modalidad, tarifas de herramientas, versión del precio y moneda. Marcar los recuentos ausentes como desconocidos. Los [tokens de razonamiento de OpenAI](https://help.openai.com/en/articles/4936856-understanding-and-counting-tokens) pueden estar incluidos en la salida. La [contabilidad de entrada de Claude](https://platform.claude.com/docs/en/build-with-claude/prompt-caching) separa lecturas y escrituras de caché. Sumar todos los contadores duplicaría parte del consumo.
- Reservar una cota superior conservadora por inquilino, proyecto y ejecución antes de cada llamada, incluidos reintentos y agentes derivados. Compartir el registro entre réplicas. Limitar por separado solicitudes, tokens, bytes y concurrencia. Liquidar según el consumo final y conciliar con las facturas. Si un flujo termina sin informar del consumo, mantener la retención. Ofrecer un tope estricto solo cuando el proveedor y la ruta puedan aplicarlo. En otro caso, mostrar una estimación y rechazar las solicitudes que exijan un tope estricto.

## Seguridad y operaciones

**Proteger toda la ruta.** Seguir [NIST SP 800-207A](https://csrc.nist.gov/pubs/sp/800/207/a/final) y las [recomendaciones de Kubernetes para varios inquilinos](https://kubernetes.io/docs/concepts/security/multi-tenancy/) para comprobar cada límite de confianza. Antes del arranque comprobar qué controles de [aislamiento](16c-namespace-isolation.md) y [salida](16i-egress.md) pueden coexistir. Hoy el perfil aislado bloquea la pasarela compartida. Cubrir DNS, IP directa, metadatos, Services privados, sockets del host, volúmenes y accesos administrativos como exec y reenvío de puertos. Rechazar familias de red y entornos de ejecución no admitidos. Limitar quién puede cambiar rutas, leer secretos o desplegar un sustituto privilegiado. Un host o pasarela comprometidos pueden seguir actuando dentro de sus permisos. Usar nodos, pasarelas, claves o clústeres distintos si el riesgo es inaceptable.

**Controlar la salida de datos.** Poder leer una ficha de cliente no implica poder enviarla a un modelo u otro inquilino. Aplicar reglas de origen y destino en recuperación, entrada del modelo, argumentos de herramientas, registros, perfiles del navegador y exportación de artefactos. Separar el contenido sin confianza de las instrucciones privilegiadas. Para acciones sensibles, permitir solo campos validados de fuentes aprobadas. Definir plazos de borrado para espacios de trabajo, cachés, copias y evidencias conservadas. Probar la restauración y la eliminación del inquilino.

**Migrar la criptografía por conexión y finalidad.** El [código TLS](../../../src/kube/tls.rs) ya prueba la negociación híbrida con clientes compatibles. Inventariar cada salto, incluidos proveedores externos, firmantes de certificados, tokens, artefactos y auditoría, protección de claves y copias de seguridad. Registrar la protección negociada. Preferir el acuerdo híbrido de claves de TLS 1.3, como X25519MLKEM768 según [RFC 10024](https://www.rfc-editor.org/rfc/rfc10024.html). Rechazar la degradación cuando se exija esta protección. [NIST FIPS 203, 204 y 205](https://csrc.nist.gov/projects/post-quantum-cryptography) cubren ML-KEM para establecer claves y ML-DSA y SLH-DSA para firmas. Migrar las firmas por separado cuando los formatos, bibliotecas y verificadores sean interoperables. Probar rotación de claves, verificación de evidencias antiguas y restauración según un [plan de agilidad criptográfica](https://csrc.nist.gov/pubs/cswp/39/upd1/considerations-for-achieving-crypto-agility/final). Indicar las carencias. El transporte híbrido por sí solo no garantiza firmas ni permisos.

**Exponer controles de gestión mediante la API.** Ofrecer «¿Qué puedo hacer?», «¿Por qué se denegó?», «¿Quién puede aprobar?», una bandeja acotada, una cronología y totales de gasto. Autorizar por separado consulta, solicitud, respuesta, aprobación, delegación, pausa, cancelación, revocación, toma de control y exportación en cada cliente. Permitir que un servicio de seguridad suspenda una ruta sin poder leer datos de clientes. Mostrar entorno efectivo, autorizaciones pendientes, flujos activos y hora de parada confirmada. Si faltan las políticas, el presupuesto o el almacén de auditoría duradero, bloquear nuevos efectos protegidos. Mantener accesibles por separado los controles de parada y recuperación.

**Separar evidencias y diagnósticos.** Registrar la cadena de actores, la persona titular y la revisión de titularidad, la persona o grupo representado, el mandato, los identificadores de operación e intento, las revisiones de política y esquema, la decisión y el motivo, el revisor, el destino, los límites, el consumo, el resultado y la referencia al comprobante. Auditar también traspasos, denegaciones, cambios de política, uso de emergencia y acceso a evidencias. Excluir siempre credenciales y razonamiento privado. Aplicar el [nivel de auditoría](17-actor-extensions.md#niveles-de-auditoría) antes de conservar otro contenido. Exportar registros ordenados con puntos de control firmados a almacenamiento inmutable bajo control independiente. Alertar ante huecos y probar la restauración. Un administrador local puede alterar un archivo local. Si esa amenaza es relevante, exigir confirmación independiente antes del envío.

Correlacionar trazas y registros por identificador de operación. Excluir identificadores de alta cardinalidad de las etiquetas de métricas. Fijar las [convenciones GenAI de OpenTelemetry](https://github.com/open-telemetry/semantic-conventions-genai/blob/main/docs/README.md) para exportar. Alertar ante acceso inusual, aprobaciones bloqueadas, consumo de presupuesto, cargos desconocidos, pérdida de controles, limitación de CPU, presión de memoria, crecimiento del almacenamiento y retrasos en colas. Medir juntos el tiempo de revocación, la carga de las aprobaciones y el éxito de las tareas.

## Qué demostrar primero

1. **Un inquilino, una lectura y una escritura.** Ampliar la [prueba de inventario](../../../bench/node/shared-gateway.py) con una reserva simulada. Probar una persona, servicio y Job de confianza mediante HTTP. Mostrar una cronología. Probar argumentos modificados, aprobación vencida, envíos simultáneos, pérdida de respuesta y reinicio. Exigir como máximo un efecto y una liquidación. Repetir con MCP antes de ofrecer ese protocolo.
   - Delegar una consulta durante dos generaciones. En pruebas independientes, retirar un padre restrictivo, revocar un antecesor, introducir un ciclo y añadir un rol externo más amplio. Verificar que el acceso nunca aumente de forma silenciosa. Hacer que dos hijos compitan por la última unidad de presupuesto.
   - Comparar una aprobación ordinaria con una excepción patrocinada. Verificar el aviso a los padres, el alcance visible y un único uso registrado. Rechazar la repetición y la delegación sucesiva. Bloquear el envío si el patrocinador pierde autoridad o la política deniega expresamente la acción.
   - Ampliar el uso exclusivo de Ana a Soporte, retirar a Ben durante la ejecución y volver al uso personal mientras otro grupo aún tiene acceso. Verificar que Mira siga siendo la titular, el historial privado siga siendo privado, se rechacen concesiones obsoletas, se indiquen accesos solapados y una promoción posterior no reactive aprobaciones antiguas.
   - Rechazar la titularidad exclusiva de un grupo, un servicio que se haga pasar por persona y un hijo fuera del alcance aceptado por su titular. Ejecutar una tarea programada del grupo y denegar el acceso personal a sus resultados. Hacer caducar una delegación, desactivar a la titular durante la ejecución y transferir la titularidad. Verificar la suspensión, el rechazo de aprobaciones obsoletas y la atribución correcta antes y después del traspaso.
2. **Dos inquilinos y un cambio de proveedor.** Reutilizar nombres entre inquilinos, revocar una concesión durante una transmisión, recrear un espacio de nombres y restaurar una copia antigua. Verificar que no queden permisos obsoletos, fugas de caché ni efectos duplicados. Sustituir el adaptador de identidad o políticas y después la pasarela. Repetir los mismos casos de permiso y denegación. Medir latencia, memoria en reposo y demora de revocación con cada función activada y desactivada.
3. **Modelos reales y tareas delegadas.** Validar un proveedor cada vez con consumo medido, diferencias de facturación, desconexiones, llamadas simultáneas, cachés calientes, cambios de modelo y tareas derivadas. Mantener desactivados los topes estrictos sin verificar.
4. **Ejecución sin confianza.** Seguir las [pruebas de VM dedicada](16j-agent-runs.md). Exigir artefactos de arranque y política del host verificados, controles en la interfaz TAP de la VM, gestión de particiones, revocación y destrucción verificada del estado temporal. Rechazar la degradación a contenedor.

Usar [AgentDojo](https://arxiv.org/abs/2406.13352) para diseñar pruebas con resultados hostiles de herramientas y [CaMeL](https://arxiv.org/abs/2503.18813) para explorar la separación de instrucciones y datos. Medir si los revisores detectan cambios sustanciales y con qué frecuencia les interrumpe el trabajo rutinario, teniendo en cuenta la [investigación sobre interacción entre agentes y personas](https://arxiv.org/abs/2605.24309). Usar los [riesgos de agentes de OWASP](https://genai.owasp.org/agentic-applications-2026/asi03-identity-and-privilege-abuse/) como lista de amenazas. El [proyecto del NCCoE](https://pages.nist.gov/nccoe-ai-identity/index.html) y el [borrador AAuth de OpenID](https://openid.net/specs/aauth-protocol-1_0.html) siguen en desarrollo. Mantener estas integraciones sustituibles conforme aparezcan nuevas evidencias.
