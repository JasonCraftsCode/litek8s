# Especificación 17 · Ejecución de servicios y agentes sobre litek8s

**Diseño propuesto · 27 de diciembre de 2026** · [Plan de implementación](17a-actor-implementation.md) · [Estándares e investigación](17b-actor-evidence.md) · [Casos de decisión](../../specs/17-actor-cases.json) · [Inglés](../../specs/17-actor-extensions.md)

Instalar una aplicación independiente sobre litek8s para controlar qué pueden hacer las personas, los servicios SaaS y los agentes. Una sede pequeña debería poder ejecutar un servicio privado, delegar una tarea, revisar un cambio propuesto y contabilizar su coste sin una cuenta en la nube. Tras retirar la aplicación, el clúster de Kubernetes debe seguir funcionando.

Esta especificación define el comportamiento de los actores **registrados**. El [debate sobre el acceso de los actores](actor-access.md) recoge los casos de uso, las alternativas y los estándares que la fundamentan. En caso de discrepancia prevalece la especificación 17. El [registro de validación de los actores](../spec17-qualification.md) distingue las pruebas de la extensión experimental de los controles pendientes. Consulta por separado los [resultados del clúster](../spec16-qualification.md). Las garantías de producción siguen en fase de propuesta.

Usar inventario sintético para probar los contratos. La [primera aplicación real](17a-actor-implementation.md#piloto-de-desarrollo-gobernado) lleva a un agente de desarrollo desde la lectura limitada de un repositorio hasta una solicitud de cambios revisada, pasando por pruebas aisladas. litek8s es el entorno principal. Conservar el contrato de actores al sustituir el ejecutor.

## Partir del efecto

Ana pide a un agente que reserve tres unidades de SKU-42 en Oeste para el pedido R-17. Un responsable de almacén debe aprobarlo. El sistema debe poder decir a Ana quién responde del agente, qué datos puede enviar a cada destino, cuánto puede gastar y por qué se detuvo. Si el servicio de inventario confirma la operación y se pierde la respuesta, el siguiente operador debe poder recuperarla sin reservar seis unidades.

| Premisa | Consecuencia para el diseño | Fallo observable |
| --- | --- | --- |
| El software no puede asumir la responsabilidad última. | Todo servicio y agente tiene una persona titular verificada durante toda su vida activa. | Un ejecutor sin titular todavía puede enviar operaciones. |
| La autoridad procede de una relación concreta. | Separar titularidad, delegación, permiso de uso de un actor y permiso para ejecutar una operación. | Compartir un agente da acceso a los permisos de su creador. |
| El solicitante puede elegir otro cliente. | Comprobar la misma acción de negocio en todas las vías que permiten llevarla a cabo. | HTTP acepta la misma acción que MCP rechaza. |
| Acciones permitidas por separado pueden causar juntas un efecto prohibido. | Comprobar las fuentes y los límites acumulados entre operaciones e hijos. | Un ayudante publica un resumen de existencias privadas. |
| El componente que controla un recurso puede imponer sus límites. | El host controla el aislamiento, la pasarela limita rutas, el conector controla el envío y la aplicación controla sus registros. | Un manifiesto anuncia un aislamiento que el nodo no ofrece. |
| Un efecto remoto y una transacción local pueden fallar de forma independiente. | Guardar la intención, reservar una sola vez y conciliar mediante un identificador estable de operación. | Un tiempo de espera agotado provoca una segunda escritura o libera un cargo incierto. |
| Cada componente residente consume memoria y añade posibles fallos. | Compartir procesos cuando lo permita la confianza. Poder retirar cada extensión. | Una función sin uso añade un observador o una extensión caída bloquea cargas ajenas. |

## Despliegue y límites de confianza

Instalar `litek8s-actors` como binario Rust con publicación independiente e imagen OCI propia. El [despliegue mínimo en el clúster](17c-actor-components.md#qué-queda-en-ejecución) ejecuta un Pod coordinador con Service privado, registro persistente, API de actores y destino MCP. Personas, agentes y servicios pueden usarlo sin cuenta de Kubernetes. No se necesita código de actores, almacén de identidades ni registro de herramientas en el servidor API de Kubernetes o en `litek8s mcp`.

```text
Clientes de actores ──► API de actores / MCP ──► Coordinador ──► Registro privado
                                                     ▲
                                        asignaciones │ observaciones
                                                     ▼
Clientes del clúster ──► API Kubernetes ◄────── Ejecutor (identidad acotada)
                                │
                                ▼
                         Job de confianza ──► Pasarela ──► Conector ──► App
```

**Desplegar Pods requiere acceso a la API de Kubernetes de litek8s.** En el perfil de ejecución, el ejecutor de `litek8s-actors` recibe una asignación aprobada del coordinador y usa su propia ServiceAccount con permisos acotados para crear y gestionar el Job. litek8s crea, planifica y ejecuta sus Pods. El ejecutor verifica su identidad, informa del estado y gestiona la cancelación y la limpieza. El [instalador SaaS](17c-actor-components.md#niveles-de-integración-saas) opcional usa una identidad independiente para Deployments y Services aprobados.

El coordinador y las cargas de los agentes no reciben credenciales de la API de Kubernetes. El perfil de solo gestión puede funcionar sin ejecutor. Las llamadas protegidas pasan por el conector, que obtiene el permiso del coordinador. Los datos y claves del proveedor quedan fuera de la API de Kubernetes.

| Responsable | Función exclusiva y opción predeterminada | Límite al sustituirlo |
| --- | --- | --- |
| litek8s | Autenticación de Kubernetes, RBAC, admisión, planificación, identidad de Pod, ejecución, controles de red del host, cuotas y limpieza | API de Kubernetes y capacidades anunciadas por el nodo. Desconoce mandatos de grupo, precios de modelos y colas de aprobación. |
| Coordinador | Servir la API de actores y MCP en un proceso. Resolver identidades y exigir las comprobaciones de autorización configuradas. Gestionar catálogo, bandeja, operaciones, presupuestos y eventos. | Único escritor en una base SQLite privada en almacenamiento persistente. Sin credenciales para la API de Kubernetes ni claves de aplicaciones de destino. |
| Ejecutor | Conciliar asignaciones aprobadas, registrar los UID de Job y ServiceAccount antes de activar, verificar el Pod efectivo y limpiar. Acceder a la API de Kubernetes mediante una biblioteca cliente sustituible. | API autenticada de asignaciones. Permisos de Kubernetes por espacio de nombres. Sin autoridad para aprobar, cambiar políticas ni gastar. |
| Pasarela | [Agentgateway](https://agentgateway.dev/docs/standalone/latest/) compartido para TLS, comprobación de identidad, límites de tráfico y enrutamiento. | Despliegue independiente en el puente. No puede autorizar un envío ni acceder al registro. |
| Conector | Adaptador privado para una acción aprobada. Convertir la solicitud autorizada exacta en una llamada al proveedor y devolver evidencia verificada. Controlar propuesta, adjudicación, envío y conciliación. | Aceptar solo tráfico autenticado y vinculado a la solicitud. Limitar secretos y acciones del proveedor a su dominio de confianza. |
| Aplicación con integración nativa | Comprobar inquilino, objeto, campos, versión y regla de negocio en la misma transacción que el efecto. Registrar el identificador de operación y el comprobante. | API tipada o adaptador revisado con controles equivalentes. Rechazar la ruta protegida si queda una vía más amplia. |
| Operadores e integraciones | MCP, automatización y una CLI opcional aplican las mismas decisiones según el solicitante. La interfaz gráfica de gestión corresponde a otro proyecto. | [Opciones predeterminadas y alternativas para las 16 responsabilidades](actor-access.md#mapa-de-componentes). Ninguna extensión lee la base privada de otro componente. |

Usar módulos del coordinador para la lógica que requiera una sola transacción. Separar procesos cuando cambien los dominios de confianza, las credenciales o las necesidades de escala. Ejecutar complementos de terceros como contenedores sin privilegios o servicios remotos mediante interfaces autenticadas. Evitar código cargado dinámicamente en el servidor de la API o el nodo. No exigir malla, proxy por Pod, intermediario de mensajes ni un nuevo tipo de recurso de Kubernetes. Un futuro adaptador GitOps podrá reconciliar la configuración declarativa mediante la misma API. Mantener un registro único de referencia para aprobaciones, autorizaciones temporales vigentes y gastos.

**Flujo del operador.** Elegir perfil y proporcionar fuentes de identidad, referencias a puntos de acceso y secretos, raíces de confianza, adaptadores y límites locales. Añadir la identidad del clúster de destino y los vínculos de espacios de nombres al habilitar la ejecución. La comprobación previa detalla versiones, privilegios y cambios propuestos antes de instalar. Inscribir a una persona propietaria verificada mediante una invitación de un solo uso con autenticación independiente y exigir su aceptación antes de habilitar solicitudes. Instalar la aplicación no concede ningún rol de actor. Conservar la recuperación sin la extensión activa. Exponer por API el acceso efectivo, propietario, revisiones pendientes, coste y operaciones de parada autorizadas. Explicar las denegaciones sin revelar registros de otro inquilino.

### Confianza y aislamiento entre inquilinos

- **Estándar.** Confiar en la infraestructura del clúster. Separar credenciales de operador y actor. Un administrador del host que pueda sustituir el coordinador o montar su volumen aún puede vulnerarlo. Restringir la creación de cargas, exec, reenvío de puertos y acceso a secretos y copias.
- **Alta garantía.** Administrar coordinador, diario, claves y evidencias independientes fuera del control del clúster de cargas. Exigir confirmación independiente antes de envíos protegidos. Un clúster comprometido podría falsificar observaciones o leer el invitado. Exigir ejecución verificada y atestación independientes para las garantías que dependan de ese host. Rechazar esas operaciones sin pruebas suficientes.

Empezar con una organización por despliegue. Desde el principio, limitar cada registro, consulta de claves, restricción de unicidad, caché, cola, evento, cuota y restauración a un inquilino verificado. El espacio de nombres por sí solo no lo identifica. Validar por separado el alojamiento compartido con identidad, políticas, claves, administradores y recuperación independientes por inquilino.

En ambos perfiles mantener la recuperación bajo custodia independiente. Tratar instrucciones, resultados de herramientas, cabeceras y entradas de inquilinos como datos sin confianza. Declarar rutas sin gestionar antes del registro.

### Accesos separados incluso con inicio de sesión único

| Ámbito | Autoridad | Qué concede |
| --- | --- | --- |
| Clúster | [Autenticación de litek8s](../auth.md) y RBAC de Kubernetes | Verbos de Kubernetes sobre recursos del clúster, incluidas llamadas del servidor MCP del clúster. Sin funciones de actor ni derechos de aprobación. |
| Actores | Registro de actores, políticas configuradas y concesiones vigentes | Operaciones limitadas al inquilino mediante la API de actores y MCP. Sin kubeconfig, suplantación en Kubernetes ni permiso para aplicar manifiestos arbitrarios. |
| Ejecución de cargas | Ejecutor instalado por el operador con ServiceAccount propia | Ejecutar Jobs aprobados en espacios dedicados y gestionar solo los Pods asignados. Nunca pasa credenciales de Kubernetes a un actor ni sirve de proxy genérico del clúster. |
| Ciclo de vida de aplicaciones | Instalador o adaptador de Helm autorizado por separado | Desplegar aplicaciones aprobadas en espacios de nombres designados. Acceder a una instalación externa existente exige una concesión propia. |

**Ejemplo.** Ana puede aprobar una solicitud de inventario sin acceso al clúster. Ben puede operar el clúster sin ver la bandeja de Ana mediante la API de actores. Si Ana también mantiene el clúster, conceder cada función explícitamente y auditarla en su propio sistema. Retirar su vinculación del clúster deja intacta su concesión de actor. La suspensión verificada de su identidad en el emisor compartido afecta a ambos sistemas según sus propios límites de actualización y revocación.

Reutilizar el proveedor de identidad existente si es compatible. Para las sedes que incorporen OpenID Connect (OIDC) autoalojado, [Rauthy es la opción predeterminada](17c-actor-components.md#almacenamiento-del-proveedor-de-identidad). Se mantiene el registro local con certificados sin servidor de identidad.

Una sede puede utilizar fuentes de identidad distintas o el mismo [emisor de OpenID Connect](17b-actor-evidence.md#interfaces-y-orientaciones-publicadas). Separar registros de clientes, audiencias, consentimiento y almacenes de credenciales del clúster y de los actores. Cada sistema asocia de forma independiente emisor y sujeto verificados. El identificador de sujeto por pares puede diferir entre clientes. Nunca unir identidades por correo electrónico ni copiar automáticamente los grupos de Kubernetes a funciones de actor.

Para el acceso federado, usar audiencias de recurso distintas para la API de actores y MCP. Cada uno acepta solo los tokens de acceso que le corresponden. Rechazar tokens de identidad, credenciales del clúster y tokens que abarquen varios de estos recursos. Configurar el emisor para impedir que se combinen audiencias del clúster y de actores. La [comprobación del clúster](../../../src/kube/token_auth.rs) acepta una lista que contenga el ID de su cliente. Si no puede separarse la emisión, usar otro emisor o raíces de confianza de certificados independientes. Nunca reenviar el token del solicitante al otro sistema.

### Gestión de Pods

El **administrador del clúster litek8s** conserva acceso completo mediante Kubernetes a todas las cargas y registros de Helm, incluso los ocultos para `litek8s-actors`. Solo el administrador puede incorporar un Pod existente a la gestión de actores, cambiar su nivel de acceso o retirarlo. Usar la interfaz de administración del clúster incluso si el servicio de actores está inactivo. Ni el servicio ni un actor pueden concederse acceso. Administrar el clúster no otorga por sí solo derechos de aprobación de actores.

| Cómo llega un Pod al clúster | Acceso inicial de `litek8s-actors` |
| --- | --- |
| Creado por el servicio dentro de una asignación aprobada | `fullControl` automático mientras dure la gestión. Incluir Pods creados mediante una cadena verificada de controladores de Job o Deployment. No se exige una concesión manual por réplica. |
| Creado por otra vía, incluida una instalación directa con Helm | `none`. El administrador puede conceder `readOnly` o `fullControl` para un Pod concreto. El permiso no incluye los demás Pods, el controlador ni la instalación de Helm. |

`readOnly` permite ver, listar y observar los Pods seleccionados. `fullControl` añade edición (`patch`, `update`) y eliminación (`delete`), sujetas a validación y admisión de Kubernetes. Comprobar los permisos del actor solicitante en cada operación y renovar la aprobación al cambiar el plan aprobado. Ningún modo da acceso a la consola ni a los registros del Pod. Para cambiar de forma duradera el estado deseado de un controlador se necesita autoridad independiente sobre él. El controlador puede sustituir un Pod eliminado.

**Traspaso.** Registrar administrador, UID de clúster, espacio de nombres y Pod, inquilino, responsable humano, acceso anterior y nuevo, motivo y revisión de la concesión. Exigir que el responsable acepte antes de habilitar el control. Cambiar la gestión no transfiere la responsabilidad empresarial ni modifica `ownerReferences`. Una reducción o retirada explícita prevalece sobre la incorporación automática para ese UID, incluso tras reiniciar. La reincorporación requiere una nueva concesión del administrador.

**La retirada implica `none`.** Mantener el Pod en ejecución. Nunca eliminarlo, reiniciarlo ni desinstalarlo al retirarlo. Bloquear acciones nuevas y tareas de limpieza pendientes, cerrar observaciones, limpiar vistas en caché y conciliar operaciones ya enviadas. Si un controlador aún puede sustituir o eliminar el Pod en nombre del servicio, exigir un traspaso independiente del controlador o permisos más limitados antes de confirmar la retirada. El administrador decide si incluye las réplicas futuras. Conservar las pruebas de auditoría restringidas. Ver [permisos de Kubernetes](17c-actor-components.md#permisos-de-kubernetes) y [pruebas de traspaso](17a-actor-implementation.md#pruebas-de-traspaso-de-pods).

### Instalaciones directas con Helm

Instalar un chart de Helm directamente en el plano de control de litek8s no otorga a `litek8s-actors` **visibilidad ni control**. Aplicar esta regla a las instalaciones existentes y futuras, incluso si las realiza una persona que también administra actores. El [agente del nodo](../../../src/kube/node_authz.rs) sigue ejecutando los Pods asignados. Nunca usar sus credenciales ni observaciones como fuente de descubrimiento para los actores.

Solo el administrador del clúster puede compartir una instalación concreta con un inquilino de actores. Usar una concesión revocable por instalación. Compartir inicio de sesión, pertenecer al espacio de nombres, añadir una etiqueta al chart o tener permiso para invocar la aplicación no crea esa concesión. La concesión fija el acceso máximo. Comprobar los permisos y aprobaciones vigentes de cada actor en cada lectura o acción.

| Acceso | Facultades del servicio de actores |
| --- | --- |
| Oculto (`none`, predeterminado) | No recibir inventario ni acceso a las cargas a través de la instalación. Una concesión independiente para un Pod solo cubre ese Pod. Omitirla del descubrimiento por API y MCP, búsquedas, recuentos, eventos, telemetría y cachés. Consultar un identificador supuesto da la misma respuesta que consultar una instalación inexistente. |
| Solo lectura (`readOnly`) | Mostrar metadatos aprobados, revisión, salud y estado depurado de esa instalación. Sin cambios, reconciliación, exec, valores en bruto, manifiestos ni credenciales. |
| Control total (`fullControl`) | Añadir operaciones autorizadas del ciclo de vida de esa instalación, incluidas actualización, reversión y desinstalación. Exigir titularidad humana aceptada y los controles habituales de la acción. Sin acceso general al clúster, a recursos ajenos ni facultad para ampliar la concesión. |

Exigir una nueva concesión explícita para ampliar el acceso. Al reducirlo, caducar o revocar la concesión, bloquear nuevas operaciones no permitidas, invalidar vistas en caché y cerrar los flujos afectados. Conservar evidencias de auditoría restringidas y conciliar las operaciones ya emitidas. Retirar el acceso nunca desinstala la aplicación. Ver [controles del clúster](17c-actor-components.md#acceso-a-instalaciones-de-helm) y [validación](17a-actor-implementation.md#pruebas-de-aislamiento-de-instalaciones-de-helm).

## Contrato de autorización

Cada registro tiene inquilino, identificador inmutable y revisión. Usar emisor y sujeto verificados para personas, UID del clúster y espacio de nombres para la ubicación e identidad vigente de la carga para la ejecución. Un inquilino puede abarcar varios espacios de nombres. El administrador de la sede los vincula explícitamente. Nombres, alias de modelos e identificadores de sesión nunca prueban la identidad.

| Registro | Datos y reglas obligatorios |
| --- | --- |
| Actor y titularidad | Tipo, identidad de confianza, una persona titular principal, aceptación, vigencia y revisión. Incluir servicios de plataforma, actores raíz e hijos creados automáticamente. Una persona puede aceptar de antemano una plantilla acotada de hijos. Validar cada instancia. |
| Padres y concesiones | Exigir al menos un padre restrictivo por defecto. Registrar y revisar expresamente las raíces del inquilino. Rechazar ciclos. Cada concesión identifica emisor, destinatario, origen, acciones, objetos, campos, condiciones, audiencia, límites, caducidad y profundidad restante. Delegar exige derechos tanto de uso como de delegación. Desactivar por defecto la delegación sucesiva. |
| Uso y mandato | Derechos independientes de descubrimiento, invocación, inspección, edición, uso compartido, delegación y administración. Un mandato especifica grupo, desencadenantes autorizados, acciones, datos, destinos, presupuesto y caducidad. Exigir una persona responsable o delegada identificada en cada nivel de grupo que dirige el trabajo. |
| Acción y revisión | Esquemas de entrada y salida versionados, efectos, revisión del destino, política de datos, límites del proveedor, revisores elegibles, cuórum y caducidad. Una pregunta aporta información. El acceso crea una concesión. Una aprobación satisface un requisito de revisión. |
| Ejecución e intento | Ejecución, iniciador, persona o grupo representado, concesión de uso o mandato, versión del actor, plazo y presupuesto compartido. Cada intento recibe identidad y espacio de trabajo nuevos, una generación estrictamente creciente y autorización temporal con caducidad. |
| Operación y evidencias | Identificador estable, resumen de la intención, revisiones de dependencias, decisiones, aprobaciones, adjudicación del envío, reservas, comprobantes, resultado, liquidación y limpieza. Mantener un historial de solo adición junto al estado actual. |

### Derechos de invocación y ejecución

Comprobar por separado quién puede invocar la operación y con qué permisos se ejecuta. Fijar el modo en el catálogo de acciones revisado. Vincularlo a propuesta, concesiones, vista del revisor y comprobante. Nunca cambiar de modo para eludir una denegación.

| Modo | Autoridad necesaria | Ejemplo |
| --- | --- | --- |
| `delegated` (predeterminado) | El sujeto representado puede realizar y delegar la acción. El agente tiene una concesión completa dentro de sus límites. | Ana delega una reserva para West. |
| `service` | El solicitante puede invocar una función concreta para ese objeto. El servicio o agente tiene una concesión explícita propia para ejecutarla y sus propios padres restrictivos. Aplicar ambas vías, las restricciones de datos del solicitante, los campos de resultado permitidos y los límites compartidos. | Un empleado pide su nómina. El servicio puede leer los registros subyacentes. El empleado no puede elegir a otra persona, consultar la base de datos ni heredar esa credencial. |

El permiso de invocación nunca transmite los permisos internos del servicio a un hijo ni al solicitante. Rechazar comandos, URL o consultas genéricas bajo una concesión más limitada. Una concesión directa fuera del límite restrictivo del actor sigue requiriendo el procedimiento de excepción.

### Funciones de los padres

Registrar explícitamente cada relación y su alcance. Aplicar todas las funciones asignadas si un padre tiene varias. Interpretar los padres existentes sin tipo como `restrictive`. Rechazar funciones desconocidas, ciclos y eliminación de la última restricción sin registro revisado como raíz.

| Función | Efecto |
| --- | --- |
| `restrictive` | Aplicar la intersección de los límites vigentes de todos los padres restrictivos. Un padre también puede emitir una concesión si tiene autorización independiente para delegar. |
| `delegating` | Aportar una concesión completa y acotada. Exigir al emisor derechos vigentes de uso y delegación. Sin permiso automático para combinar concesiones. |
| `supervising` | Ejercer solo facultades de supervisión expresas, como pausar o revocar. Sin acceso automático a datos, aprobación, ejecución ni delegación. |

Un padre de desarrollo puede conceder lectura de un repositorio y otro de pruebas, una prueba aislada. Combinarlas exige aprobación explícita del flujo, la transferencia de datos y el efecto acumulado. Cada paso sigue exigiendo una concesión completa y todas las restricciones aplicables. Nunca combinar el verbo de una concesión con el recurso de otra. Volver a comprobar dependencias y presupuestos compartidos en cada paso. Tratar la adición o retirada de una función como un cambio de padres.

### Quién decide y quién registra la decisión

Configurar por separado la autenticación, las fuentes de datos y la autorización. Un solo producto puede ofrecer las tres funciones. Usar los mismos identificadores de actor, contrato de operación y controles en todas las combinaciones.

- **Proveedor de identidad.** Autenticar a la persona o servicio y determinar quién controla la credencial. Asociar emisor y sujeto verificados a un actor registrado del inquilino. Para un agente o servicio en ejecución, verificar por separado la carga y el intento. Un directorio puede proponer un titular. Solo una persona verificada puede aceptar.
- **Fuentes de datos.** Usar solo atributos vigentes con correspondencia explícita, como pertenencia al equipo y solidez de la autenticación. Respetar las restricciones de alcance y audiencia del token. Un rol o grupo aporta datos para evaluar permisos. No acredita consentimiento, relación de dependencia ni derecho a delegar.
- **Decisión de política.** El coordinador evalúa [CEL y Cedar de forma nativa](#lenguajes-de-políticas-nativos). Dar preferencia a CEL Policy YAML para las comprobaciones nuevas. Un autorizador externo validado puede decidir cualquier permiso que se le asigne expresamente. Evaluar por separado si se puede aceptar la titularidad, usar un actor, ejecutar una acción, delegarla o actuar como revisor. La elegibilidad para revisar nunca cuenta como voto.
- **Coordinador.** Determinar todas las comprobaciones necesarias. Verificar la titularidad humana aceptada, el aislamiento entre inquilinos, la función de cada padre, la cadena exacta de concesiones y cualquier excepción patrocinada por separado. Al emitir, volver a comprobar la elegibilidad, exigir separación de funciones, contar votos, consumir aprobaciones y reservar límites compartidos. Registrar evidencias aunque otro sistema haya decidido todos los permisos. La aplicación sigue aplicando sus propias reglas de objetos y negocio.

### Asignar una sola autoridad a cada comprobación

Para cada inquilino, tipo de actor, acción versionada, ámbito de recursos y comprobación identificada, elegir una sola autoridad mediante configuración revisada. El catálogo inicial asigna expresamente cada comprobación a CEL Policy YAML. Validar políticas y entradas con el esquema versionado. Una asignación externa sustituye solo la comprobación indicada. Puede cubrir todas las comprobaciones configurables si el proveedor las admite. Las restricciones independientes adicionales siguen siendo obligatorias. Conservar explícitamente las prohibiciones transversales al trasladar una regla. Rechazar lagunas, correspondencias ambiguas y condiciones incompatibles antes de activar. El solicitante no puede elegir el evaluador.

**Ejemplo.** Ana pide al agente de soporte que reserve tres unidades en Oeste. El proveedor de la empresa puede decidir si Ana puede reservar esas unidades. Si no evalúa agentes o delegaciones, una política de Cedar puede comprobar el derecho de Ana a delegar esa acción y una regla independiente de CEL puede comprobar el permiso del agente para ejecutarla. El coordinador comprueba que existe la concesión, que cada padre obligatorio permite la acción, que la persona titular sigue activa, que la revisión terminó y que queda presupuesto. Si el proveedor solo comprueba la pertenencia al almacén, aporta ese dato. No puede autorizar la cantidad.

Exigir que todas las comprobaciones obligatorias permitan la acción. Una denegación la bloquea. Los tiempos de espera agotados, las evidencias ausentes u obsoletas, las solicitudes incompatibles y los errores de evaluación la bloquean como `unavailable`. Nunca cambiar de autoridad al fallar una comprobación. Una solicitud puede quedar `pending` si se permite pedir acceso o revisión. No autoriza la ejecución. Volver a comprobar antes del envío. Registrar comprobación, autoridad, revisión de correspondencias, sujeto, decisión, vigencia y motivo. Incluir revisión de política e identificadores de reglas determinantes cuando estén disponibles. Exigir evidencia de revisión cuando el recurso la requiera.

Consultar las [combinaciones de proveedores](actor-access.md#hacer-explícita-la-autoridad) y el [ejemplo de configuración](17c-actor-components.md#asignación-de-comprobaciones-de-política).

### Entrada común de las políticas

El coordinador construye una [entrada `v1alpha1`](../../specs/17-policy-input.schema.json) para cada comprobación a partir del mismo estado verificado de la operación. Ambos motores usan los mismos datos. La versión selecciona el esquema. Exponer cuatro variables a las políticas.

| Variable | Origen y significado |
| --- | --- |
| `principal` | Sujeto cuyo permiso se comprueba, con `type`, `id` inmutable dentro del inquilino y atributos vigentes. Evaluar por separado cada padre restrictivo obligatorio y cada otorgante pertinente. |
| `action` | Identificador versionado exacto del catálogo, como `inventory.reserve@1`. Resolver los alias de protocolo antes de comprobarlo. |
| `resource` | `type` e `id` verificados del destino, con los campos y condiciones previas que exige la acción. Comprobar que el identificador corresponde al inquilino y al destino resuelto. |
| `context` | `tenant` verificado, comprobación `check`, solicitante autenticado `caller` y argumentos canónicos `arguments` con sus valores predeterminados. Vincular por separado `initiator`, `actingFor` y `workload` cuando corresponda. Cambiar el sujeto evaluado nunca cambia el solicitante. |

Fijar para cada acción y comprobación un esquema que amplíe la base, declare los atributos permitidos y rechace los campos desconocidos. Validar toda la entrada antes de elegir una rama. Rechazar datos de identidad o permisos aportados por el solicitante. Verificar inquilino, procedencia, vigencia y revisiones además de la estructura. Reconstruir las entradas al enviar. Mantener las credenciales fuera de los datos de las políticas.

CEL recibe registros tipados y la acción como cadena. Cedar recibe las entidades del sujeto y del recurso, `Action::"<action>"` y un registro de contexto. Fijar en el catálogo la correspondencia de tipos e identificadores de entidades, aislar los inquilinos y cargar solo relaciones verificadas. Convertir una lista en un conjunto de Cedar solo si se declara sin orden y con valores únicos. Rechazar antes de activar cualquier correspondencia que pierda información. Consultar la [entrada del almacén](17c-actor-components.md#asignación-de-comprobaciones-de-política).

### Lenguajes de políticas nativos

Usar **[CEL Policy YAML](https://github.com/cel-expr/cel-policy)** para las nuevas comprobaciones locales. Permite combinar expresiones de Common Expression Language (CEL) en reglas con nombre. Elegir **Cedar** para políticas existentes o cuando las jerarquías de entidades y las prohibiciones explícitas faciliten la revisión de un permiso. El coordinador ejecuta ambos evaluadores en su propio proceso. Cada uno lee directamente su formato.

Para cada comprobación local, el catálogo revisado vincula una sola autoridad (`authority`) a un formato (`format`), una fuente versionada y un esquema de entrada. Mantener esta configuración fuera del documento de política. Rechazar asignaciones incompletas o incompatibles, claves duplicadas y campos no admitidos antes de la activación. Nunca deducir el formato del contenido ni reintentar con otro analizador.

| Autoridad | Formato del catálogo | Entrada y decisión |
| --- | --- | --- |
| `cel` | `cel-policy-yaml` (predeterminado) | Una política en el formato YAML del proyecto CEL con `name` y `rule`. Evaluar las entradas de `match` en orden y usar la primera salida aplicable. Admitir `variables` de ámbito local con evaluación diferida y reglas anidadas. |
| `cel` | `cel-expression` | Una expresión CEL como forma abreviada de una regla con una única salida incondicional. |
| `cedar` | `cedar-text` o `cedar-json` | Un conjunto de políticas en texto de Cedar o [JSON de Cedar](https://docs.cedarpolicy.com/policies/json-format.html). Validarlo con el esquema de Cedar. Permitir solo si se aplica una regla `permit` y ninguna `forbid`. En los demás casos, denegar. |

**Contrato de decisión de CEL.** Comprobar los tipos de toda la política antes de activarla. Exigir un único resultado `bool` no opcional. Usar una salida final incondicional como `output: "false"` para cubrir las solicitudes sin coincidencias. Rechazar decisiones opcionales, agregadas o de otros tipos no booleanos. Solo `true` concede el permiso. `false` lo deniega. Los [ejemplos del almacén](17c-actor-components.md#asignación-de-comprobaciones-de-política) muestran cómo expresar una misma comprobación en ambos lenguajes.

### Decisión y motivo

Declarar el tipo `kind` de cada comprobación en el catálogo revisado. Una comprobación `grant` solo determina si existen permisos ordinarios. Una comprobación `restriction` verifica una condición obligatoria. Mantener las prohibiciones en comprobaciones independientes para que una concesión ausente no las oculte. Rechazar clasificaciones ambiguas antes de activar. Registrar una [decisión y un motivo](../../specs/17-policy-result.schema.json) por comprobación junto con el sujeto evaluado y las evidencias.

| Decisión | Motivo | Correspondencia |
| --- | --- | --- |
| `unavailable` | `invalid_input` | Faltan datos obligatorios, son inválidos o no están verificados. Una colección vacía verificada es válida. |
| `unavailable` | `stale_evidence` | Los datos han caducado o la revisión disponible es demasiado antigua. |
| `unavailable` | `timeout` | La comprobación supera el plazo. |
| `unavailable` | `evaluation_error` | La evaluación falla, supera su límite de coste o genera algún diagnóstico de error de Cedar, incluso junto con un permiso. |
| `unavailable` | `invalid_result` | La autoridad no devuelve ningún resultado o devuelve uno inválido. |
| `deny` | `prohibited` | Se aplica una regla `forbid` de Cedar, incluso junto con un permiso, falla una restricción o el proveedor confirma una prohibición expresa. |
| `deny` | `missing_grant` | Solo para una comprobación `grant` con evidencias completas y vigentes. CEL devuelve `false`, Cedar no encuentra permisos ni prohibiciones aplicables o el proveedor asignado confirma la ausencia de la concesión. |
| `deny` | `unclassified_denial` | Un proveedor deniega sin evidencia suficiente para distinguir entre ausencia y prohibición. Un `false` externo sin más datos es definitivo para esta solicitud. |
| `allow` | `granted` | CEL devuelve `true`, Cedar permite o el proveedor asignado permite expresamente la comprobación sin errores. |

**Combinar comprobaciones.** Conservar todos los resultados de la vía elegida. Devolver la primera fila aplicable de la tabla, sin importar el orden de evaluación. La ausencia de un resultado obligatorio cuenta como `invalid_result`. Solo el éxito unánime satisface los permisos. El coordinador sigue exigiendo titularidad, revisión y límites compartidos.

**Patrocinio.** La solicitud ordinaria sigue denegada. El coordinador solo puede ofrecer una solicitud aparte si la titularidad y todos los padres siguen siendo válidos. Debe faltar al menos una concesión y todos los fallos deben ser `missing_grant`. Deben cumplirse todas las restricciones y la política debe permitir expresamente solicitar una excepción para esa carencia concreta. Solo entonces el coordinador asigna `true` a `mayRequestException`. En los demás casos asigna `false`. Este indicador no concede derechos de ejecución. Volver a verificar el [patrocinador independiente, la nueva concesión y la revisión](#orden-de-evaluación) antes de enviar. Nunca deducir la elegibilidad de un booleano, un mensaje o una aprobación.

Registrar con la decisión el tipo de comprobación, la autoridad, el formato, la versión del evaluador y las revisiones de política y esquema. Revisar los cambios de formato o lenguaje según las [reglas vigentes](#gobernar-los-cambios-de-autoridad). Comparar la regla propuesta con los casos registrados antes de activarla. Conservar la revisión vigente si falla la validación.

### Gobernar los cambios de autoridad

Usar los mismos mecanismos de solicitud, revisión y evidencia para cambiar quién puede actuar. Mantener estos controles en el coordinador. Se aplican a clientes de la API, administradores e integraciones de directorio.

Elegir el perfil de gobernanza al registrar la sede. Se aplica a toda la sede con independencia de si una tarea representa a una persona o a un grupo.

- **Organizativo** (predeterminado). Exigir revisores independientes y el cuórum configurado para operaciones sensibles. Identificar a la misma persona entre cuentas. Bloquear la operación si faltan revisores.
- **Personal** (instalación individual explícita). Permitir al titular confirmar una propuesta del agente o una edición acotada de política solo cuando lo permitan las reglas vigentes. Exigir autenticación reciente resistente al phishing en una sesión humana separada. Marcar el registro `owner_confirmation` e indicar la ausencia de revisión independiente. No cuenta como voto independiente. Las operaciones que exigen independencia, incluidas las excepciones patrocinadas, siguen bloqueadas si faltan las personas necesarias.

Cambiar de perfil requiere revisión según las reglas activas e invalida las aprobaciones afectadas. Nunca reducir garantías por falta de revisor. Exigir gobernanza organizativa antes de compartir una instalación personal. Para cambiar de perfil, usar una regla de registro preconfigurada para verificar a una segunda persona que solo pueda revisar la transición. Activar sus derechos permanentes por separado.

- **Anticipar el efecto.** Mostrar quién gana o pierde acceso, descendientes afectados, destinos de datos, límites de gasto y trabajo pendiente. Por ejemplo, compartir el agente de Ana con Soporte podría habilitar a 30 personas. Ninguna obtiene su historial privado ni sus credenciales personales. Presentar los nuevos derechos de ejecución como un cambio separado.
- **Aprobar el cambio según las reglas vigentes.** Exigir una persona autorizada independiente para ampliar la delegación, cambiar quién puede aprobar o relajar una salvaguarda. Vincular la aprobación a la propuesta exacta y a la revisión vigente. Una política propuesta no puede autorizar su propia instalación. Volver a comprobar antes de activar e invalidar las decisiones afectadas. Una reversión es un nuevo cambio registrado.
- **Revisar y retirar acceso.** Asignar revisor y fecha límite a las concesiones y mandatos sensibles. Exigir renovación explícita o suspenderlos al vencer. Adelantar la revisión si cambian titularidad, relación laboral, padres o alcance del grupo. Bloquear de inmediato nuevas acciones afectadas al perder la autoridad exigida. Seguir los efectos en curso hasta conciliarlos. Registrar quién decidió, por qué, las revisiones anterior y posterior y cuándo se aplicó el cambio.

La sede puede usar un sistema de gobierno de identidades como [midPoint](https://docs.evolveum.com/midpoint/features/current/object-governance/) para gestionar la titularidad y las [revisiones de acceso](https://docs.evolveum.com/midpoint/features/current/) de toda la organización. Verificar alcance, origen y vigencia de cada decisión importada. Una revisión de un rol permanente no puede aprobar un pago o llamada de API concretos. Son decisiones del proyecto orientadas por la [guía de gobernanza de NIST AI RMF](https://airc.nist.gov/airmf-resources/playbook/govern/).

### Orden de evaluación

1. Verificar solicitante, carga cuando corresponda e inquilino. Comprobar que haya una persona titular activa que haya aceptado la responsabilidad por cada servicio y agente gestionado de la ruta elegida, incluidos padres obligatorios, dependencias de plataforma y servicio de destino. La falta de titular suspende el trabajo dependiente aunque el agente ejecutor tenga titular. Un directorio de confianza o una identidad humana registrada localmente debe acreditar que el titular es una persona. Exigir su aceptación autenticada. Un nombre de usuario de Kubernetes es insuficiente. Proteger la primera instalación con un registro controlado por el operador y una credencial de recuperación independiente.
2. Elegir persona o grupo representado, finalidad y modo de ejecución del catálogo. Verificar derechos de uso y alcance del solicitante. En ejecución delegada exigir delegación del sujeto representado. En ejecución de servicio verificar tanto la invocación como la concesión del servicio. Trabajar para un grupo exige mandato explícito y desencadenante autorizado. Nunca sumar permisos de miembros ni cambiar de vía tras una denegación. La promoción y la degradación cambian quién puede usar el actor. Historial privado, credenciales, titularidad y permisos de ejecución se mantienen separados.
3. Identificar la acción del catálogo y comparar toda la solicitud con una cadena completa de concesiones. La delegación ordinaria queda limitada por la **intersección** de los derechos vigentes de todos los padres restrictivos obligatorios, el alcance delegable del emisor, cada concesión y las funciones del hijo. Conservar condiciones heredadas, aprobaciones, plazos y presupuestos agregados. Rechazar ciclos, dependencias ausentes y comparaciones de alcance que el adaptador no pueda demostrar.
4. Aplicar restricciones de plataforma, inquilino, destino de datos, carga y aplicación. La denegación explícita es definitiva. Si faltan permisos ordinarios, preferir que una persona autorizada actúe con su propia identidad. El hijo solo puede actuar si la política permite expresamente una excepción y un patrocinador independiente con permiso para realizar y delegar esa operación exacta emite una concesión aparte. Vincular la excepción al hijo, patrocinador, efecto exacto propuesto, motivo, pagador, límite y plazo corto. Aplicar todos los límites compartidos. Volver a verificar al patrocinador al enviar. Ni solicitante ni patrocinador pueden ocupar un puesto de revisión independiente, aunque usen otra cuenta. Sin suficientes personas independientes, mostrar la operación como no disponible. Una aprobación por sí sola no otorga permisos. Marcar **Excede los permisos del padre**, avisar a los padres y a seguridad, limitar a un solo uso y prohibir la delegación sucesiva. Ninguna excepción anula la titularidad ni los controles obligatorios.
5. Combinar las [decisiones y motivos de los permisos](#decisión-y-motivo). Una [decisión externa de AuthZEN](https://openid.net/specs/authorization-api-1_0-final.html) aporta una comprobación booleana. Solo el coordinador determina el estado del flujo. Indicar un motivo junto con `deny`, `unavailable`, `pending` o `allow`. Solo `allow` permite continuar. Volver a comprobar las dependencias al enviar.

**Cambios y revocación.** Versionar pertenencia a grupos, titularidad, concesiones y política. La pérdida de cualquier padre obligatorio suspende el acceso dependiente. Cambiar el conjunto de padres exige nuevas concesiones. Restablecer una relación nunca reactiva una concesión revocada. Los derechos adquiridos después nunca amplían una concesión vigente. Invalidar descendientes afectados, decisiones en caché, flujos y trabajo en cola. Comprobar vías solapadas de acceso por grupos antes de dar por terminada una reducción de alcance. El [intercambio de tokens OAuth](https://www.rfc-editor.org/rfc/rfc8693.html#section-2.1) no proporciona esa propagación.

### Sucesión y agentes hijos autónomos

Delegar la supervisión por tiempo limitado mantiene la titularidad. En un traspaso previsto, confirmar la entrega autorizada y la aceptación verificada de forma atómica. Un sucesor verificado puede aceptar de antemano para actores concretos, un desencadenante preciso como una baja confirmada y una caducidad. Aprobarlo previamente bajo la gobernanza actual. Al activarse, verificar de nuevo evidencias, elegibilidad del sucesor, consentimiento y revisión de titularidad. Confirmar un único sucesor, invalidar las autorizaciones temporales del titular anterior, conservar la atribución y volver a autorizar el trabajo pendiente. Cerrar sesión, una sugerencia del directorio o una interrupción no activan el traspaso.

Si se pierde el titular y no se puede confirmar un traspaso válido, suspender los actores afectados, revocar autorizaciones temporales, detener el trabajo de forma segura y avisar a los operadores. Mantener contención, conciliación y reasignación independientes. Nunca continuar sin titular.

Permitir a los agentes crear hijos temporales o persistentes mediante una plantilla versionada con titularidad humana aceptada. Autorizar por separado creación, cambios de instrucciones, selección de modelos y herramientas, asignación de presupuesto, delegación sucesiva, sustitución y retirada. Por defecto usar hijos temporales sin delegación sucesiva. Limitar profundidad, descendientes totales, concurrencia, duración, cómputo y gasto de todo el árbol. Reservar capacidad atómicamente antes de crear. Una sustitución invalida la identidad anterior y conserva límites consumidos y cargos pendientes. Exigir nueva aprobación fuera de los límites de la plantilla.

### Autoridad a lo largo de una tarea

**Identidad y vigencia.** Asociar los alias verificados a una única persona para la titularidad, el cuórum y la separación de funciones. Si no se puede demostrar independencia, no contar el segundo voto. Los actores anteriores de un token intercambiado solo sirven para auditoría. Consultar el grafo de concesiones vigente. Para cada dato externo exigido registrar fuente, revisión si existe, hora de observación y antigüedad máxima. Invalidar ante una señal verificada de revocación. Si falta una actualización o caduca la evidencia, exigir resincronización antes de permitir operaciones dependientes. Un evento anterior nunca puede restablecer acceso. La autorización temporal local caduca como máximo al vencer la primera evidencia requerida.

Vincular cada versión protegida de un objeto a la revisión mínima de política que exige. Si la réplica está atrasada, consultar la autoridad o rechazar. Si no se pueden comparar revisiones, exigir una comprobación en el recurso con garantías de orden equivalentes. La revocación local se ordena con la adjudicación. Mostrar por separado el retraso del proveedor y el tiempo de las autorizaciones locales restantes.

**Datos e intención.** Solo las entradas de control autorizadas pueden cambiar finalidad, acciones, destinos o límites de una tarea. Los resultados de herramientas pueden aportar datos validados, nunca políticas, credenciales ni revisores. El primer perfil rastrea las fuentes de todo el intento. No puede observar qué bytes usó un modelo.

- Empezar por las fuentes de las entradas, el espacio de trabajo y cualquier contexto restaurado. Antes de entregar una lectura protegida, el conector debe registrar de forma duradera la fuente y sus restricciones en el intento. Una lectura que exija este registro no admite una concesión sin conexión. Bloquear la entrega si falla el registro.
- Acumular restricciones por intersección. Comprobar los permisos vigentes de las fuentes al reutilizar y al adjudicar. Serializar cambios de este conjunto con las adjudicaciones. Vincular la adjudicación al contenido exacto del envío o a referencias inmutables. Los resúmenes, artefactos y mensajes transmiten las restricciones acumuladas a destinatarios e hijos antes del acceso. Ignorar cualquier lista de fuentes más reducida que declare el modelo.
- Tras leer una previsión y luego el catálogo público sigue prohibida la exportación al inventario. Reiniciar no elimina la restricción. Solo un intento limpio sin datos heredados empieza vacío. Si hay entradas que eluden el conector, incluir todas las fuentes accesibles o bloquear la exportación si se desconoce el conjunto. Relajar restricciones exige una transformación autorizada y auditada por separado.

**Consecuencia acumulada.** Para R-17, reservar como máximo tres unidades entre todas las operaciones, incluidas las de hijos y las de resultado incierto. Usar la misma clave de límite por inquilino, pedido y artículo aunque cambien la sesión o el protocolo. La aplicación comprueba también el límite al escribir por cualquier vía. Mostrar al revisor el objetivo original, efecto acumulado, fuentes, destinatario real, coste máximo, reversibilidad y cambios desde la última revisión. Exigir autenticación reciente resistente al phishing en aprobaciones sensibles. Permitir corregir la tarea sin aprobarla. Invalidar la propuesta anterior al cambiar la finalidad. La conciliación sigue disponible.

### Supervisión y alertas

Asignar la [supervisión](17f-actor-oversight.md) a una persona, un servicio de reglas en un contenedor ordinario o un agente de IA. Delimitar por separado la observación, los avisos, la intervención, la recuperación y la revisión de solicitudes. Empezar por detectar y alertar. Una regla de respuesta verificada puede pausar un intento. Un historial sin incidentes nunca concede permisos.

Reutilizar [rutas de notificación](17g-notification-routes.md) para el clúster, la salud de los actores y la supervisión. Cada componente selecciona sus propios canales, direcciones de correo, números de teléfono, destinos de Slack y contactos de reserva. Compartir el calendario de avisos no da acceso a los eventos de origen.

## Interfaces y consistencia

Estos nombres definen el contrato `v1alpha1` propuesto. Autenticar cada solicitud. Obtener inquilino e identidad del contexto verificado. Acotar cada clave de creación del cliente por inquilino, iniciador autenticado, actor ejecutor, sujeto representado y método lógico entre protocolos. Exigir una clave al crear y una revisión esperada al modificar. Los reintentos idénticos devuelven el resultado existente tras comprobar el acceso. Reutilizar una clave con otro contenido o escribir con una revisión obsoleta devuelve un conflicto.

**Clientes de gestión.** Servir la API HTTPS versionada bajo `/v1alpha1` y [MCP por HTTP con transmisión](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http) en `/mcp` desde el coordinador. Las rutas de la tabla son relativas al prefijo de la API. Ambos transportes invocan los mismos manejadores de autorización y operaciones en el proceso. Autenticar en cada entrada. Verificar orígenes y credenciales de MCP en cada solicitud. No pasar MCP por el clúster como proxy ni reenviar un token al portador de MCP al destino REST.

Ofrecer `access_preview`, `operation_propose`, `request_get` y `operation_get` a clientes MCP autorizados. Proponer no puede activar un envío. Excluir de MCP aprobaciones humanas, asignaciones, adjudicaciones, comprobantes y herramientas de clúster. Limitar las interfaces internas a las identidades de servicio correspondientes. Un [adaptador stdio](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports) opcional para clientes locales usa credenciales acotadas de actor y las mismas restricciones de herramientas. Nunca cargar el kubeconfig del usuario.

Las aprobaciones reservadas a personas exigen una llamada independiente a la API con autenticación del revisor, revisión exacta de la solicitud y resumen de la intención. Para decisiones sensibles exigir evidencia vigente del nivel de garantía indicado. Ni una confirmación MCP ni iniciar sesión equivalen a consentir. Una CLI opcional puede enviar la llamada con la identidad propia de la persona revisora. Mantener operativa la gestión sin la CLI ni una interfaz gráfica integrada.

| Solicitante e interfaz | Contrato |
| --- | --- |
| Administradores y titulares · `POST /actors`, `POST /ownership/{id}/accept` | Preparar una propuesta con una persona verificada como candidata a titular y una plantilla permitida. Solo la aceptación de esa persona o una aceptación previa aplicable puede activarla. Registrar alcance, revisión y condiciones de sucesión aceptados. Vincular los hijos a la plantilla y reservas de los antecesores. |
| Clientes · `POST /access/preview` | Explicar derechos de invocación y ejecución, funciones de padres, comprobaciones pendientes, funciones de revisión elegibles y límites estimados para el solicitante. No produce concesión ni aprobación duradera. |
| Clientes · `POST /operations`, `GET /operations/{id}` | Enviar versión de acción, destino, versión esperada, argumentos y referencia de propósito. Devolver ID de operación, identidad verificada, resumen, dependencias y restricciones efectivas. Si falta revisión, incluir ID de solicitud y siguiente función elegible dentro del ámbito del solicitante. La propuesta por sí sola nunca emite permiso de envío. |
| Clientes · `POST /runs`, `GET /runs/{id}` | Elegir versión aprobada del actor, perfil, revisión de entorno si procede, entradas, finalidad, límites y plazo. Devolver identificador, intento vigente, entorno real, diferencias respecto al plan aprobado, referencias a solicitudes y estado de limpieza. Nunca aceptar una especificación arbitraria de Pod. |
| Revisores y solicitantes · `GET /requests`, `GET /requests/{id}` | Bandeja y evidencias limitadas a su ámbito. Devolver efecto exacto, resumen, revisión, cambios desde la revisión anterior, pagador, límite, caducidad, excepciones y acciones disponibles. Ocultar datos ajenos. |
| Revisores · `POST /requests/{id}/decisions` | Respuesta, aprobación, rechazo o concesión autenticados con revisión de la solicitud y resumen revisado. Exigir separación de funciones, revisores distintos, caducidad y requisitos de aprobación humana. Una notificación de retorno o confirmación MCP por sí sola no puede aprobar. |
| Operadores · `POST /actors/{id}/changes`, `POST /runs/{id}/cancel` | Previsualizar y aplicar mediante políticas los cambios de titular, sucesión, funciones de padres, uso compartido, ciclo de vida de hijos, suspensión y concesiones. Cancelar invalida el intento antes de limpiar. Devolver por separado resultados bloqueados, en curso y confirmados. |
| Ejecutor · `GET /assignments`, `POST /attempts/{id}/observations` | Cursor acotado, revisión de asignación, digest de plantilla, plazo y generación. Comunicar identidades, entorno, condiciones y limpieza observados. Rechazar generaciones obsoletas. Volver a listar si se pierde el cursor. |
| Conector · `POST /operations/{id}/claim` | Autenticar al conector y vincular solicitud normalizada, carga e intento. Comprobar de nuevo la autoridad. Solo un resultado `issued` confirmado puede autorizar el envío a la llamada ganadora. Un duplicado puede consultar el estado sin obtener otro derecho de envío. |
| Conector · `POST /operations/{id}/receipts` | Autenticar la fuente de evidencias y cotejar inquilino, cuenta del proveedor, operación y resumen. Deduplicar en ese inquilino y cuenta por ID de comprobante. Una repetición idéntica no cambia nada. Aislar evidencias contradictorias o que no correspondan sin cambiar saldos. |
| Conciliación · `POST /operations/{id}/close` | Exigir autoridad independiente para cerrar una operación sin resolver. Pedir al conector evidencia definitiva con la clave original. Si vence el plazo, el resultado sigue siendo desconocido. |
| Observadores · `GET /events` | Cursor ordenado y acotado con repetición y detección de huecos. Ocultar datos sensibles antes de exportar. Deduplicar por inquilino e identificador de evento. Los sistemas de análisis no pueden autorizar ni liquidar gasto. |
| Operadores · `GET /integrations` | Mostrar perfiles de gobernanza, confianza y auditoría, ubicación del actor, nivel de integración SaaS, límites aplicados, proveedores seleccionados, ubicación local o remota, estado, permisos necesarios y capacidades deshabilitadas con sus motivos. Ocultar secretos de destinos y limitar resultados al ámbito del solicitante. |

Usar `202` con referencia de estado para trabajo pendiente, `403` para denegación, `409` para cambios de intención o revisión, `429` para límites agotados y `503` si faltan comprobaciones obligatorias. Incluir un código estable de motivo y un identificador de correlación. Un reintento puede leer el estado existente pero nunca reutilizar una credencial de envío. El vencimiento del plazo de transporte no demuestra que la operación careciera de efecto.

### Una operación entre clientes

La primera acción protegida de inventario usa HTTP. Agentgateway termina TLS, valida la identidad proyectada, limita el tráfico y dirige la petición a un único conector privado. Eliminar cabeceras de identidad aportadas por el cliente. Usar TLS mutuo. Exigir una declaración reciente y firmada para el conector que vincule carga, ruta, método y resumen de la solicitud o verificar el token original dentro del mismo límite de confianza de la pasarela con vinculación equivalente. Rechazar repeticiones, sustituciones y cabeceras de identidad sin firma. El conector comprueba asignación vigente y destino final. Solo él posee la credencial del proveedor. Bloquear la ruta si no se demuestra el vínculo de identidad. Una comprobación previa de la pasarela nunca consume una aprobación.

1. El cliente envía la acción tipada y una clave estable `requestKey` en el cuerpo JSON. El conector crea o recupera la operación mediante el coordinador. El cliente no necesita una llamada previa. Si se pierde la primera respuesta, puede recuperarla repitiendo la misma propuesta con la misma clave.
2. Para una revisión pendiente devolver HTTP `202` con `{"operationId":"op41","status":"pending"}` sin llamar al proveedor. Las consultas autenticadas de estado nunca activan la ejecución. Para continuar tras la aprobación, enviar la misma acción y clave con el `operationId` recibido. Tratar el ID como referencia de continuación excluida del contenido original asociado a la clave. Cotejar clave, operación e intención registradas. Ningún identificador otorga acceso. Comprobar de nuevo solicitante e intento vigentes. Devolver el estado existente ante duplicados, incluso si se perdió la respuesta de adjudicación.
3. El futuro adaptador MCP para ejecutar acciones de negocio lleva estos campos como argumentos declarados de la herramienta y devuelve el objeto de estado en el [contenido estructurado de la herramienta](https://modelcontextprotocol.io/specification/2026-07-28/server/tools) con su equivalente textual serializado. Adaptar el formato a la revisión negociada. La revisión de negocio pendiente nunca pide al modelo que apruebe. Cambiar de protocolo no puede generar otra operación.

### Qué aprueba el revisor

Obtener la forma canónica de las entradas validadas tras aplicar valores predeterminados mediante [RFC 8785](https://www.rfc-editor.org/rfc/rfc8785.html). Rechazar campos ambiguos. Mantener dos registros.

- **Intención revisada.** Calcular el resumen de inquilino, operación, actor y versión, iniciador y sujeto representado, finalidad y versión, acción y esquema, argumentos, entradas inmutables, objeto y precondición, destino, pagador, límites, caducidad y términos de la excepción. Mostrar al revisor ese mismo efecto. Vincular la aprobación al resumen y a la autoridad aplicada, incluidas las asignaciones de titularidad, funciones de padres, modo de ejecución, perfil de gobernanza, identidades de concesiones y mandato, restricciones de origen y regla de revisión.
- **Evidencias de decisión.** Registrar revisiones reales, vigencia y elegibilidad de revisores al revisar y al adjudicar. Volver a evaluar con los datos vigentes, incluida la generación del intento. Un cambio de política ajeno puede admitirse si se demuestra que siguen iguales autoridad, efecto y requisitos de revisión. La pérdida de permisos deniega, la falta de evidencias bloquea y un cambio de intención o fundamento exige nueva revisión. Nunca cambiar de concesión de forma silenciosa ni conservar una aprobación tras un traspaso de titularidad, cambio de padres o nuevo cuórum.

### Límite de la transacción

1. Guardar la propuesta. Una lectura ordinaria permitida puede usar una concesión local acotada si lo permiten la demora de revocación y el seguimiento de fuentes. Las lecturas sensibles, llamadas de pago y escrituras requieren una adjudicación nueva.
2. **Vía predeterminada.** En una transacción del registro, volver a comprobar autoridad, autorización temporal y aprobaciones, garantizar unicidad, reservar cantidad y dinero agregados, consumir la aprobación, marcar la adjudicación como `issued` y añadir evento de auditoría y registro de exportación. Solo tras confirmar puede recibir permiso de envío el conector ganador. Nunca mantener la transacción abierta durante una llamada de red.
3. **Confirmación independiente opcional.** Cuando se exija, sustituir el paso 2 por dos transacciones. Primero confirmar solo una reserva y solicitud de auditoría, bloqueando la aprobación para esta operación. No existe permiso de envío. Verificar la confirmación independiente de esta reserva e intención. En la segunda, volver a comprobar condiciones y plazo, usar las retenciones existentes y confirmar juntos consumo de aprobación, emisión y registros de auditoría del paso 2. Una cancelación, revocación o vencimiento antes de emitir permite anular la reserva, invalidar la aprobación y liberar ambas retenciones atómicamente. Rechazar confirmaciones tardías. Registrar la emisión por separado.
4. El ganador coteja la petición saliente real, usa el identificador estable de operación ante el proveedor y envía como máximo una vez dentro del plazo. Desactivar reintentos transparentes. Una revocación confirmada bloquea una emisión posterior. Tras emitir, intentar la contención, pero tratar una respuesta perdida, un fallo o una cancelación como `unknown` hasta tener pruebas. Esto incluye un fallo antes de que el conector recibiera el permiso. Nunca volver a emitir al consultar o al vencer el plazo.

### Resolver un efecto incierto

El servicio de inventario sintético serializa la ejecución y la operación autorizada `closeIfAbsent` con la misma clave única de inquilino, cuenta del proveedor e ID de operación. Ambas exigen el resumen original. La escritura confirma juntos el efecto y el comprobante. El cierre devuelve ese comprobante si ganó la escritura. En otro caso, confirma una marca duradera que garantiza cero efectos y cero cargos. Toda escritura tardía debe rechazar el ID cerrado. Repetir el cierre devuelve la misma evidencia. Conservar las marcas al restaurar mientras sean posibles envíos tardíos o repeticiones.

Una consulta sin resultado no demuestra nada. Conservar ambas retenciones hasta que evidencias verificadas permitan liquidarlas. Un efecto definitivo sin consumo final liquida solo la cantidad y mantiene el dinero reservado. Registrar `billing_pending`. Aceptar un comprobante distinto de consumo final ligado al efecto verificado y liquidar cada dimensión una vez. Una marca verificada de efecto y cargo nulos libera ambas retenciones. Un proveedor sin cierre atómico ni evidencia final equivalente no puede ofrecer recuperación automática por ausencia. Escalar para conciliación sin liberar capacidad ni repetir a ciegas. La reversión es una operación nueva.

La API de recuperación de inventario también debe enumerar comprobantes y marcas de cierre por inquilino y cuenta del proveedor autorizados, con cursor de instantánea estable y posición final verificable. Las [pruebas de restauración](17a-actor-implementation.md#recuperar-cambios-posteriores-a-la-copia) deben encontrar operaciones que faltan en la copia.

Seguir por separado decisión, envío, resultado, facturación y limpieza. Una cancelación puede coexistir con una escritura completada, una factura pendiente y un Pod eliminado. El éxito en Kubernetes no demuestra un efecto de negocio. Los [casos de decisión](../../specs/17-actor-cases.json) fijan el comportamiento observable.

## Qué puede imponer la sede

| Perfil | Ejecución y contención | Condición para publicarlo |
| --- | --- | --- |
| Ensayo | Coordinador local, identidades sintéticas, reloj determinista, proveedores simulados y estado desechable | Sin cambios de clúster, credenciales de proveedores reales ni efectos externos |
| Solo gestión | Un Deployment coordinador y Service privado con credenciales reales de actor, API y MCP | No requiere cliente de clúster, ejecutor, conector ni pasarela. Desactivar ejecución y envío. Habilitarlos después exige nueva autorización. |
| Tarea de confianza | Una imagen aprobada por el administrador, un Job OCI restringido, ServiceAccount y espacio de trabajo temporales, límites de recursos, plazo y sin token general de la API | Primer objetivo real. Un servidor Linux con RBAC obligatorio, crun e IPv4 integrados y ruta compartida del puente. Solo código de confianza. |
| SaaS | Deployment y Service privados, entrada autenticada, identidad por revisión y política de datos y copias. Declarar el [nivel de integración](17c-actor-components.md#niveles-de-integración-saas) de cada ruta. | Usar integración nativa para la prueba de inventario. Validar aparte los controles de salida de Pods de larga duración. |
| Tarea o complemento sin confianza | MicroVM dedicada por intento con verificación de host, componentes de arranque, imagen, almacenamiento, interfaz de red y destrucción | Bloquear hasta que las [especificaciones 15](15-bundled-microvm-pods.md) y [16j](16j-agent-runs.md) demuestren aislamiento y revocación en ese entorno exacto. Un intérprete firmado puede ejecutar entradas sin confianza. |

**Entornos de agentes.** [Elegir el aislamiento según el código que pueda ejecutarse](17d-agent-environments.md). El contenedor o la microVM y los servicios externos deben imponer todos los límites del permiso incluso si se elimina el harness. Derivar del mismo plan la configuración del harness y las herramientas visibles para el modelo tras verificar esos controles. Rechazar accesos excesivos aunque el harness los oculte. Editar un parche, probarlo y publicarlo requieren decisiones independientes.

### Dónde se ejecuta un actor

| Registro | Evidencias y controles |
| --- | --- |
| Agente gestionado | El ejecutor verifica la carga real y los controles del host. Permitir solo operaciones cuyos requisitos cumpla el entorno observado. |
| Agente gestionado externamente | Registrar agente, titular humano e identidad externa, incluso en un portátil, clúster remoto o servicio alojado. Exigir evidencia vigente de un verificador aprobado para cualquier garantía que dependa del entorno. En otro caso limitar el acceso a operaciones controlables en la API de actores, pasarela o destino. |
| Solicitante externo | Autenticar al solicitante para las operaciones expuestas explícitamente. Sin identidad de carga gestionada ni permisos heredados. Un agente o servicio que invoque como tal sigue necesitando un responsable humano verificado en este inquilino. |

Registrar el límite en la vista previa y las evidencias. Un cliente remoto puede solicitar una compilación gestionada sin recibir credenciales del clúster. No afirmar control de sus archivos locales, acceso a internet, gasto externo ni apagado. Revocar bloquea nuestras rutas. Mostrar la terminación remota como pendiente de confirmación hasta observarla de forma independiente.

Priorizar litek8s. Mantener asignación, evidencias, cancelación y limpieza del coordinador independientes de Kubernetes. Un adaptador para Kubernetes estándar, Linux independiente o un proveedor externo debe demostrar cada capacidad anunciada. Cada adaptador se valida por separado.

**Integración de Jobs de confianza.** La [ruta actual](../../../src/kube/egress.rs) es opcional. Un [Job de confianza](../agents.md) ordinario usa la red normal. Su ruta compartida exige un espacio de nombres dedicado bajo control del administrador y distinto del [perfil aislado](16c-namespace-isolation.md) que hoy bloquea las pasarelas. Solo el ejecutor puede enviar allí la plantilla aprobada. No darle permiso para definir la política del espacio, cambiar rutas o concederse acceso. Comprobar el Job real, el Pod efectivo, los controles del nodo y el puerto de la pasarela antes de habilitar un destino.

Para este perfil mantener el destino TLS en el puente configurado del servidor. Desplegar la pasarela de forma independiente en el host con ese vínculo. Puede haber un proveedor remoto detrás. Una dirección genérica de Service no sustituye a un destino validado. La [protección del host](../../../src/kube/agent/netpol.rs) debe estar activa antes de iniciar el proceso y durante interrupciones. Cubrir IP directa, Services traducidos, DNS, metadatos, familias de red no admitidas y flujos existentes. [Las reglas de NetworkPolicy son aditivas](https://kubernetes.io/docs/concepts/services-networking/network-policies/#the-two-sorts-of-pod-isolation) y por sí solas no pueden imponer este límite superior.

Antes de reanudar el Job, registrar los UID del clúster, espacio, Job y ServiceAccount, ejecución, generación, intento, digest de la imagen y ruta. Marcar el intento como no preparado. Hasta que el ejecutor compruebe independientemente el Pod efectivo, propietario, protección y asignación, permitir solo consultas autenticadas de disponibilidad. Devolver `503` mientras se espera y reintentar solo esa lectura dentro del plazo. Nunca adjudicar ni enviar antes de estar preparado.

Vincular de forma permanente un único UID de Pod verificado al intento. Incluso un [Job de una sola finalización puede arrancar dos veces](https://kubernetes.io/docs/concepts/workloads/controllers/job/). El primer token que llega no puede elegir el Pod. Rechazar otro UID, invalidar asignaciones ambiguas y exigir un intento nuevo tras la contención.

La pasarela verifica vínculo, emisor, claves del clúster, firma, vigencia y audiencia exacta `litek8s.dev/agentgateway`. Cotejar las [declaraciones proyectadas](../../../src/kube/sa_token.rs) y los [datos firmados de ruta, ejecución, intento y UID del Job](../../../src/kube/egress.rs) con esa asignación. Obtener los UID del clúster y espacio de nombres del registro de confianza y las observaciones actuales. Usar claves de firma de confianza y observaciones vigentes del ejecutor sin kubeconfig en la pasarela. Un perfil que exija [TokenReview](https://kubernetes.io/docs/concepts/security/service-accounts/#authenticating-service-account-credentials-in-your-own-code) requiere un verificador autorizado por separado y comprobación explícita de la audiencia. Sigue siendo necesario comprobar el intento vigente. Rechazar evidencias ausentes u obsoletas. Los 600 segundos de la proyección son la vigencia de la credencial. Nunca permiten seguir operando 600 segundos tras la revocación.

**Identidad de quien envía.** El token proyectado sigue siendo una credencial al portador. Una copia válida puede reutilizarse mientras el Pod esté activo. Limitar este perfil al ensayo de confianza con datos sintéticos. Para protegerse frente a la copia de tokens, exigir prueba independiente de posesión de una clave vinculada al intento y comprobarla en la pasarela. La credencial del Job termina allí. Para MCP protegido con OAuth usar el [perfil de autorización HTTP](17b-actor-evidence.md#perfiles-de-protocolo-y-contabilidad) con credenciales propias por destino.

**Contención durante fallos.** Invalidar el intento caducado en la pasarela, almacenamiento y ejecutor antes de sustituirlo. Dejar de aceptar operaciones protegidas nuevas al perder autoridad. Exigir caducidad independiente en cada punto de control. Un ejecutor desconectado puede dejar un proceso vivo. Marcar su estado como pendiente de confirmación hasta que el host demuestre la limpieza. Evitar prometer un tiempo máximo de parada en un perfil sin mecanismo local que lo imponga.

## Contratos de sustitución

Usar la [tabla de integraciones opcionales](17c-actor-components.md#integraciones-opcionales) para elegir un módulo integrado, adaptador independiente o servicio existente. Una biblioteca solo se distribuye en una compilación revisada de la extensión. Un servicio tiene identidad propia y titular humano. Registrar qué datos aporta, qué decisiones puede vetar y si puede causar un efecto externo. No dar credenciales de envío a una integración de solo lectura.

Distinguir `allow`, `deny` y `unavailable` en el límite del adaptador. Cada comprobación obligatoria de la vía de concesión elegida debe permitirla expresamente. Distinguir la falta de concesión ordinaria de una prohibición obligatoria. Solo la primera admite una nueva solicitud patrocinada. Los datos ausentes u obsoletos, errores de evaluación y plazos agotados bloquean el envío. Registrar revisión del adaptador y motivo. Solo el coordinador puede enviar a revisión una operación elegible. Un error nunca se convierte en una solicitud de excepción.

Cada adaptador anuncia versión de interfaz, operaciones y revisiones de protocolos admitidas, comportamiento de identidad y revocación, destinos elegibles, límites aplicados, transmisión continua, cancelación, consulta de comprobantes, cierre atómico, listado de recuperación e idempotencia. El operador fija versiones aprobadas y verifica las capacidades declaradas con los mismos casos. La ausencia de garantías exigidas bloquea la ruta. Fijar las versiones alfa exactas. Tras la estabilización, rechazar versiones mayores incompatibles, ignorar solo adiciones opcionales y nunca perder una restricción obligatoria al traducir.

Para una integración nativa usar su mecanismo público de descubrimiento y una correspondencia fijada. Para un adaptador propio exponer `GET /capabilities` con TLS mutuo. Vincular identidad del destino, inquilinos permitidos, versiones de acciones y referencias de secretos en la configuración del operador. Las capacidades anunciadas solo pueden restringir esa política. Fijar plazo para cada llamada, limitar respuestas y colas y aislar fallos por ruta. Permitir reintentos de consultas. Nunca repetir un envío por una política genérica de transporte.

| Integración | Comportamiento obligatorio |
| --- | --- |
| Identidad y política | Verificar personas mediante certificados de cliente de confianza u OIDC federado y vincular la identidad de carga al intento. Asignar las comprobaciones a CEL, Cedar o a un autorizador externo validado. Autenticar por separado las llamadas de servicio a ese proveedor. Preservar localmente la titularidad verificada, los límites de delegación, aprobaciones independientes y límites estrictos. |
| [Harness del agente](17e-harness-adapters.md#un-contrato-de-ejecución) | Gestionar contexto, solicitudes al modelo y llamadas a herramientas. Aceptar un catálogo filtrado para el intento. Mantener fuera del harness las credenciales de proveedores, las decisiones de aprobación, los controles, la contabilidad y las evidencias oficiales de auditoría. |
| API, MCP y A2A | Traducir HTTP, gRPC y MCP a la misma operación de negocio. Filtrar el descubrimiento y comprobar los argumentos reales, servidor y esquema. Autorizar por separado las lecturas de recursos, solicitudes de datos, actualizaciones de tareas, notificaciones de retorno, artefactos y concesiones derivadas. Mantener la aprobación fuera de la conversación. Limitar ramificación y profundidad. |
| Modelos y consumo | Fijar el alias a una revisión, región, funciones, política de datos y precio aprobados. Separar sesiones y caché por inquilino, sujeto, permisos y modelo. Volver a validar al cambiar de ruta. Nunca transferir el historial de forma silenciosa. Las propuestas de herramientas vuelven a pasar por autorización. |
| Gasto y capacidad | Reservar unidades monetarias enteras, solicitudes, tokens y bytes en todos los límites de antecesores, incluidos reintentos y agentes derivados. Separar frecuencia, concurrencia y límites locales de CPU, memoria, almacenamiento y tiempo. Conservar consumo nativo y datos normalizados de entrada, salida, razonamiento, lecturas y escrituras de caché con reglas de inclusión. Marcar como desconocidos los valores ausentes. Rechazar topes estrictos si no se puede garantizar un máximo. |
| Datos y secretos | Comprobar origen, lector, destino, finalidad y retención en cada transferencia. Preferir memoria efímera. Usar almacenamiento cifrado y referencias acotadas a secretos. Eliminar credenciales del solicitante antes de inyectar las del proveedor. Nunca entregar claves del proveedor a un Job. |
| Evidencias y operaciones | Correlacionar auditoría de Kubernetes, decisiones y comprobantes del proveedor por operación. Exportar puntos de control firmados y ordenados a almacenamiento independiente. Exigir confirmación independiente antes del envío si se contempla la manipulación local. Excluir contenido del diario y de las exportaciones de diagnóstico. Alertar ante huecos, cambios de privilegios, cargos desconocidos, pérdida de contención y presión de recursos. |

### Niveles de auditoría

| Nivel | Evidencias conservadas |
| --- | --- |
| Esencial (predeterminado y mínimo) | Inquilino, cadena de actores, titular, modo, concesiones y revisiones de política, decisiones, aprobaciones, identificadores de operación e intento, tiempos, destinos, costes, comprobantes, resultados y limpieza. |
| Detallado | Añadir metadatos depurados de comandos y herramientas, revisiones de modelo y referencias de artefactos sujetos a las restricciones de origen. |
| Forense | Autorizar por separado entradas y salidas concretas antes de capturarlas. Guardar el contenido cifrado fuera del diario con claves distintas, lectores restringidos y acceso auditado. Guardar solo una referencia opaca en el diario. |

Excluir credenciales y razonamiento privado del modelo en todos los niveles. Exigir finalidad, plazo de conservación, política de borrado y lectores autorizados por inquilino y clase de datos. Verificar la depuración antes de almacenar. Si la captura obligatoria no puede ser segura, bloquear la operación. En los demás casos omitir el contenido opcional inseguro y registrar la omisión. Conservar registros esenciales para evitar repeticiones y conciliar efectos pendientes.

### Transporte y claves de firma

Registrar la protección de transporte negociada por salto e inventariar por separado las claves de certificados, tokens, artefactos, auditoría y copias. Preferir TLS 1.3 híbrido según [RFC 10024](https://www.rfc-editor.org/rfc/rfc10024.html). Rechazar la degradación en rutas que lo exijan. Validar por separado firmas poscuánticas, rotación de claves y verificación de evidencias antiguas según la [política de migración](actor-access.md#seguridad-y-operaciones). Indicar saltos sin protección.

## Cuándo modificar litek8s

Empezar por la API pública, después la configuración y después un adaptador externo. Incorporar un **mecanismo general** a litek8s cuando solo el host o servidor pueda imponerlo o una prueba comparable demuestre una mejora sustancial de consumo, rendimiento, fiabilidad o simplicidad operativa. Una función de uso amplio puede justificarse si elimina trabajo privilegiado duplicado para varias cargas. Documentar la alternativa descartada, límite de confianza, coste al desactivar, actualización y reversión. Mantener las decisiones de negocio en la extensión. Mantener destinos de actores, políticas, titularidad, aprobaciones, presupuestos y facturación en el binario externo incluso si se justifica un cambio genérico en el núcleo.

| Candidato | Evidencia que justifica cambiar el núcleo |
| --- | --- |
| Vinculación de cargas de Deployments | Las observaciones ordinarias de Kubernetes no pueden vincular de forma segura una revisión en despliegue gradual a una ruta restringida. Ampliar [16i](16i-egress.md) con UID de propietarios verificados y controles de ciclo de vida para cargas generales. Nunca hacer pasar un Deployment por un Job. |
| Caducidad impuesta por el nodo o control TAP de VM | Un nodo desconectado puede seguir usando recursos locales pasado el límite prometido o puede salir tráfico fuera de la ruta protegida. Aplicar caducidad y reglas de interfaz en el nodo antes de habilitar el perfil afectado. |
| Acceso revocable a objetos concretos | Un adaptador externo no puede impedir que se herede acceso al reutilizar un nombre, cerrar una observación revocada o bloquear una escritura en conflicto. Evaluar una comprobación opcional de UID del objeto y revisión de la concesión en el servidor de API, con cancelación de flujos. Mantener la selección del administrador y la política de actores fuera de esa comprobación. |
| Observación compacta de asignaciones | Las mediciones muestran que las lecturas u observadores repetidos dominan la memoria o la carga de la API tras agrupar y almacenar en caché externamente. Comparar una proyección acotada, versionada y de solo lectura con la referencia externa. |

Cada adición debe ser opcional, conservar el comportamiento de Kubernetes para cargas ajenas, tener pruebas independientes y anunciar su disponibilidad antes del uso. Sin nuevos temporizadores, observadores ni procesos residentes al desactivar. Los cambios que no cumplan estos criterios permanecen fuera o se mantiene inhabilitada la función dependiente.
