# Especificación 17a · Plan de implementación de las extensiones para actores

**Trabajo propuesto · 27 de diciembre de 2026** · [Diseño e invariantes](17-actor-extensions.md) · [Estándares e investigación](17b-actor-evidence.md) · [Inglés](../../specs/17a-actor-implementation.md)

**Objetivo de la primera versión.** En una sede Linux desechable, instalar la extensión sin recompilar litek8s. Registrar un servicio de inventario y un agente de soporte de confianza con titulares humanos. Permitir que Ana consulte su acceso, compruebe existencias, solicite una reserva y vea cómo la aprueba otra persona. Perder la respuesta, reiniciar y recuperar un comprobante y un cargo. Revocar al agente y retirar la extensión. Otra aplicación independiente y el DNS deben seguir funcionando.

Usar existencias y cargos sintéticos. Esta versión no garantiza facturación de proveedores reales, ejecución de código arbitrario, entrada pública, salida multinodo ni alta disponibilidad. Una validación fallida bloquea el perfil afectado.

## Unidades de entrega

La [selección de proyectos de código abierto](17c-actor-components.md) propone candidatos para cada límite. Empezar el ensayo sin conexión con el evaluador integrado y comparar rusqlite para el registro. En las pruebas de sede, probar kube-rs en el ejecutor y rmcp en las pruebas de protocolo. Reutilizar los entornos de prueba existentes de Agentgateway, Distribution y OpenBao solo donde hagan falta. Mantener los servicios opcionales fuera de la instalación básica.

Empezar con un paquete Rust 2024 independiente en la ruta propuesta `extensions/actors/` para revisar cambios junto a las pruebas existentes. Darle su propio archivo de bloqueo de dependencias, CI, migraciones versionadas, compilación de imágenes y publicación. Debe compilar sin importar módulos privados de litek8s. Debe ser posible separarlo en otro repositorio sin cambiar el contrato de comunicación.

| Ruta propuesta en el paquete | Entrega |
| --- | --- |
| `contract/`, `tests/cases/` | OpenAPI, esquemas JSON, comprobaciones de compatibilidad, ejecutor determinista de casos y pruebas de conformidad de adaptadores |
| `src/domain/`, `src/store/` | Política tipada y transiciones de estado, migraciones SQL, restricciones de unicidad, comprobación de revisiones y bandeja transaccional de eventos |
| `src/api/`, `ui/`, `src/client/` | Coordinador, interfaz estática de operador y CLI bajo demanda. Todas las decisiones usan la misma API autenticada. |
| `src/runner/`, `adapters/` | Reconciliador de asignaciones, configuración de pasarela y conectores de despliegue independiente |
| `deploy/`, `tests/site/` | Manifiestos de perfil con versiones fijadas, RBAC, comprobación previa, copias de seguridad, actualización, retirada y entornos de integración desechables |

### Hitos y criterios de integración

Cada fila corresponde a un cambio revisable o una serie pequeña. Integrar solo con evidencias. Las primeras cuatro filas entregan una demostración sin conexión. Las filas 4 y 5 pueden avanzar por separado tras la fila 3. Las filas 0–7 constituyen la primera versión para una sede.

| Paso | Depende de | Trabajo y prueba de salida |
| --- | --- | --- |
| 0 · Fijar el contrato | — | Fijar revisión de litek8s, compilación de pasarela y perfil de host admitidos. Medir la referencia sin cambios. Definir identificadores, solicitud canónica, decisiones, errores, capacidades y [casos](../../specs/17-actor-cases.json). Rechazar casos ausentes, pasos desconocidos, identificadores duplicados y desviaciones de esquema. |
| 1 · Identidad y autoridad | 0 | Crear el evaluador puro con reloj y directorio simulados. Cubrir aceptación humana, creación acotada de hijos, intersección de padres, mandatos de grupo, excepciones, traspaso y revocación. Usar nombres idénticos en dos inquilinos. Rechazar titulares no humanos, ciclos, autoaprobación, pertenencia obsoleta y solicitudes construidas con concesiones inconexas. |
| 2 · Efectos duraderos | 1 | Implementar registro de operaciones, bandeja, adjudicación de envío, contabilidad, consulta de comprobantes e inventario simulado. Garantizar unicidad por inquilino y operación, uso de aprobación y comprobante de proveedor. Superar los 20 casos siguientes. Terminar el proceso en cada límite de transacción. Hacer competir operaciones distintas por la última unidad de presupuesto. |
| 3 · Ensayo utilizable | 2 | Exponer vista previa, permisos efectivos, solicitud, aprobación, explicación, cancelación, cronología y exportación por CLI e interfaz. Desactivar la red hacia proveedores. Mostrar el cambio exacto y quién paga. Responder a una pregunta no concede nada. La revocación sigue disponible si fallan las notificaciones. |
| 4 · Instalación en sede y SaaS | 3 | Añadir registro humano verificado, Service privado del coordinador, almacenamiento persistente, TLS de sede, credenciales de recuperación e identidad independiente para el Deployment de inventario. Instalar sin dar a la extensión administración global. La aplicación comprueba inquilino, revisión e idempotencia en su propia transacción. Denegar escrituras directas sin autorización. Restaurar en una sede limpia con el envío bloqueado. |
| 5 · Ejecutor de Jobs de confianza | 3 | Crear el cliente Kubernetes según la estructura documentada del Job. Empezar en suspensión, crear la cuenta propiedad del Job, validar aprobación y plantilla efectiva, activar, observar el Pod y habilitar el vínculo. Recuperar creaciones interrumpidas por UID. Cancelar, guardar el resultado y verificar la limpieza. La falta de ruta o control del nodo debe impedir activar el trabajo protegido. |
| 6 · Una ruta protegida | 4, 5 | Configurar la escucha compartida del puente. Empezar con HTTP y una acción de inventario. Añadir MCP con el mismo esquema y controles. Probar identidad, competencia por el envío, rotación y pérdida de la pasarela. Comparar decisiones, comprobantes y evidencias sin datos sensibles en ambos protocolos. |
| 7 · Validación de la versión | 6 | Ejecutar la matriz de fallos y las pruebas de recursos. Seguir la [prueba de sustitución](17c-actor-components.md#primera-prueba-de-sustitución) para comparar Cedar integrado y OPA remoto y después sustituir por separado un adaptador de políticas y el conector de inventario. Ensayar actualización, restauración y retirada completa. Publicar versiones admitidas, evidencias, consumo, límites pendientes e instrucciones de reversión. |

### Evidencias exigidas en cada hito

Usar la [revisión de investigación](17b-actor-evidence.md) para elegir las pruebas aplicables. Registrar con evidencias cada combinación como superada, fallida o sin soporte. La falta de un control obligatorio bloquea la publicación del perfil.

| Paso | Condiciones adicionales de salida |
| --- | --- |
| 0 | Registrar compilación exacta de la pasarela, protocolo a cada lado, fuente de identidad, raíces de confianza, demora de revocación, rutas de datos y controles sin soporte. Identificar el punto de control y una prueba de fallo por garantía anunciada. |
| 1–2 | Generar pequeños grafos de padres y cambios. Retirar un derecho nunca debe ampliar la autoridad ordinaria. Comparar resultados concurrentes con una referencia serializada, incluidos límites de cantidad entre hermanos, lecturas obsoletas de políticas, falta de etiquetas de origen y eventos desordenados. Introducir directamente una propuesta hostil sin depender del modelo. |
| 3 | Comparar un registro cronológico con una vista de consecuencias en tareas sintéticas equivalentes. Incluir un destinatario modificado y un control sin cambios. Informar de cambios inadvertidos, falsos rechazos, correcciones logradas, tiempo y finalización. Una corrección no puede autorizar el envío. Registrar la incertidumbre antes de afirmar que mejora la usabilidad. |
| 4–5 | Verificar procedencia de artefactos, rotación de claves y protección disponible en cada salto. Probar un firmante sin autorización, una imagen en caché tras retirar la confianza, un Pod recreado y reutilización de credenciales. Documentar la exposición del token al portador en el ensayo sintético. En perfiles vinculados al cliente exigir el rechazo del token copiado sin la clave asociada. |
| 6 | Mantener el ensayo MCP 2025-06-18 como prueba de regresión. Validar por separado 2026-07-28 frente a HTTP con la misma intención. Probar pérdida de pertenencia entre rondas, repetición de una continuación e intento de volver a una versión anterior. Un intercambio repetido de datos puede generar como máximo una adjudicación. Exigir pruebas específicas antes de anunciar OAuth, traducción o tareas. |
| 7 | Publicar las evidencias y combinaciones sin soporte. Comparar las horas de cambio en el proveedor, invalidación local, última adjudicación permitida y cierre del flujo. Verificar que la pérdida de diagnósticos no pueda deshacer una evidencia de auditoría ni liberar una retención. Cuando se requiera confirmación externa, omitirla y exigir cero envíos. Repetir la revisión ante actualizaciones y avisos de seguridad. |

## Casos de prueba del contrato

Los [casos legibles por máquina](../../specs/17-actor-cases.json) contienen entradas y resultados esperados. Implementar el ejecutor en los pasos 0–2. Restablecer cada caso a la misma solicitud pendiente con ambos padres activos, todos los titulares verificados, Ana autorizada para delegar y Lee habilitado para aprobar. Usar millonésimas enteras de una moneda de prueba. El proveedor y el coordinador mantienen estados independientes.

| Nombres de pasos | Significado |
| --- | --- |
| `answer-west`, `approve` | Responder qué almacén usar o hacer que Lee apruebe la intención pendiente exacta. |
| `request-east`, `cap-at-99` | Empezar con Este como almacén solicitado o con 99 unidades de presupuesto. |
| `disable-owner`, `revoke-west` | Desactivar a Mira o retirar Oeste de los derechos vigentes del servicio padre. Confirmar antes del siguiente paso. |
| `claim`, `claim-four`, `claim-attempt-one`, `race-claims` | Solicitar el envío registrado, sustituir la cantidad por cuatro, presentar el intento anterior uno o hacer competir dos solicitantes independientes por una operación. |
| `deliver`, `receipt` | Aplicar la solicitud ganadora en el proveedor simulado sin informar al coordinador y después entregar el comprobante solo cuando se indique. Los comprobantes repetidos son idénticos. |
| `review-as-alias`, `claim-new-purpose` | Rechazar la segunda cuenta de Ana como revisora y dejar la solicitud pendiente. En el otro caso presentar la aprobación anterior con la revisión 2 de la finalidad en la misma sesión. |
| `use-stale-replica`, `old-west-event` | Solo se puede leer la revisión 26 cuando se exige la 27 y la autoridad no está disponible. En el otro caso entregar el permiso anterior de Oeste después de revocarlo. |
| `read-forecast`, `read-catalog`, `summarize`, `pass-to-child` | El servicio padre de existencias lee una fuente, resume el SKU y lo entrega al agente de soporte. Mantener las restricciones de destino originales en ambos pasos. La escritura en inventario usa ese SKU. Comprobar el destino antes de solicitar aprobación. |
| `hold-same-order`, `hold-other-order` | Preparar una reserva incierta de un hermano por una unidad del mismo SKU en R-17 o R-18 con presupuesto monetario independiente. Conservar intacta esa retención. |
| `restart`, `lookup` | Terminar y volver a iniciar el coordinador y el conector sin repetir el efecto. La consulta obtiene el comprobante del proveedor por identificador de operación. |

Comparar solo la operación en prueba. Comprobar resultado final, adjudicaciones aceptadas, efectos contados por separado en el proveedor, unidades retenidas y liquidadas, y dinero retenido y gastado. Los límites de cantidad incluyen a todos los hermanos para el mismo inquilino, pedido y SKU. Los efectos inciertos conservan ambas retenciones. Exigir también una sola liquidación por caso completado y ninguna adjudicación en caso de denegación. En los dos casos desconocidos el coordinador debe dar la misma respuesta aunque difiera el número de efectos en el proveedor. Repetir las pruebas con cada implementación y un proveedor simulado. Nunca repetir escrituras sobre datos reales.

## Comprobaciones de integración

- **Referencia.** Partir del [registro de validación](../spec16-qualification.md), las [pruebas del flujo simulado](../../../src/agent_runs/tests.rs), la [plantilla](../../../src/agent_runs/template.rs), el [cliente real](../../../src/agent_runs/live.rs) y la [prueba de pasarela compartida](../../../bench/node/shared-gateway.py). Conservar la CLI y el registro existentes. Nunca ejecutar el cliente anterior y el nuevo ejecutor como escritores del mismo Job. Usar otro espacio de nombres para las pruebas de sede.
- **Mínimo privilegio.** El instalador controla las anotaciones del espacio, configuración de rutas, raíces de confianza y vinculaciones de roles. Conceder al ejecutor solo lecturas y observaciones necesarias, creación, parcheo y eliminación de Jobs y cuentas dedicados y observación acotada de Pods. Mantener separado el descubrimiento de UID de espacio y clúster. Denegar el acceso directo a Secrets, exec, creación de tokens y cambios de políticas. Probar llamadas permitidas y denegadas con cada identidad real.
- **Control de plantillas.** [El permiso para crear un Job](https://kubernetes.io/docs/concepts/security/rbac-good-practices/#workload-creation) puede exponer indirectamente datos montados u otra cuenta. Mantener al ejecutor dentro del perímetro de confianza y su espacio de destino sin secretos ajenos ni cuentas privilegiadas. Crear Jobs solo a partir de plantillas locales fijadas y parámetros tipados. Probar el rechazo de cambios de imagen, comando, volúmenes y cuenta. Si la sede debe contener a un ejecutor comprometido, exigir antes del registro controles de admisión independientes al crear y actualizar. RBAC por sí solo no puede comprobar la plantilla.
- **Matriz de fallos.** Probar flujo obsoleto, pérdida del directorio, retirada de un padre, reducción del acceso de grupo, salida del titular, espera agotada de política, registro lleno, espera agotada del proveedor, notificación duplicada, partición del nodo, cambio de UID del espacio, Pod eliminado, reinicio durante la limpieza y retirada de la pasarela. Forzar rutas alternativas y una NetworkPolicy permisiva. Registrar último efecto permitido, primera denegación, cierre de flujo, confirmación de limpieza y destino de cada retención. No admitir salida directa alternativa ni exposición entre inquilinos.
- **Evidencias.** Ejecutar las [pruebas del repositorio](../../../CONTRIBUTING.md#test) para el código afectado. Empezar por `dev/cargo test agent_runs` y `dev/cargo test --lib egress` para cambios de integración y ejecutar el conjunto predeterminado si cambia el núcleo. Probar la extensión por separado. Usar [hosts pequeños](../../../CONTRIBUTING.md#small-host-fixture) desechables para pruebas privilegiadas. Si faltan requisitos o pruebas esperadas, la validación falla.

### Objetivos técnicos propuestos

Son criterios propuestos para publicar una versión. Medir primero la referencia. Publicar los fallos y revisar cada objetivo solo mediante una decisión explícita de diseño.

| Pregunta | Prueba y aceptación |
| --- | --- |
| ¿Cuesta algo una extensión sin instalar? | Comparar compilaciones equivalentes en amd64 y arm64 según [16a](16a-capacity-benchmarks.md). Sin trabajo residente añadido ni regresiones sin explicar fuera de la variación de la referencia repetida. Informar de tamaño del binario, PSS del núcleo, CPU y p99 de API. |
| ¿Es viable en una sede pequeña? | Probar en frío y caliente, en reposo y con 1, 5 y 20 tareas. Medir por separado pasarela, coordinador, ejecutor, Pods y host. Objetivo inicial combinado para coordinador y ejecutor de 32 MiB de PSS en reposo y menos del 1% de un núcleo. Incluir la pasarela en la capacidad del host. Publicar la máxima concurrencia segura y rechazar el exceso antes de admitirlo. |
| ¿Son rápidos y revocables los controles? | En un host, con 10 decisiones por segundo durante cinco minutos, aspirar a p95 inferior a 25 ms para la adjudicación local, incluida la transacción del registro. Informar de p99 y fallos. Ninguna adjudicación puede ganar tras confirmar la revocación. Aspirar a cerrar los flujos en 5 segundos en nodos conectados. Dejar de renovar observaciones obsoletas y limitar las autorizaciones de lectura sin conexión a 30 segundos. Indicar aparte las demoras superiores del proveedor de identidad. |
| ¿Se recupera? | Repetir la interrupción en cada cambio de estado y restaurar una copia anterior. Sin escrituras ni cargos duplicados, concesiones reactivadas ni comprobantes confirmados perdidos. Exigir un registro conciliado o un bloqueo visible de recuperación. Tras la retirada, los recursos en reposo deben volver a los límites documentados. |

## Versiones posteriores

Tras el paso 7, validar cada línea de trabajo por separado según las [interfaces publicadas](17b-actor-evidence.md#interfaces-y-orientaciones-publicadas) y [pruebas de protocolo](17b-actor-evidence.md#perfiles-de-protocolo-y-contabilidad). Mantener instalable la versión básica sin ninguna de ellas.

1. **Federación y supervisión.** Añadir OIDC, federación de cargas, políticas externas, notificaciones de la bandeja, almacenamiento independiente de auditoría y exportación de facturas. Sustituir cada adaptador durante una ejecución paralela que evalúe decisiones sin enviar efectos. Probar recuperación ante desastres y eliminación del inquilino entre proveedores.
2. **LLM y A2A.** Simular contabilidad de tokens, aislamiento de caché, cambios de modelo, transmisión continua y presupuestos derivados. Validar cada proveedor con comprobantes y facturas. Añadir descubrimiento acotado de tareas, notificaciones, intervención humana y delegación limitada. Exigir que un tope estricto resista réplicas simultáneas y flujos parciales antes de anunciarlo.
3. **Salida SaaS y aislamiento de nodos.** Comparar un proveedor de controles existente con cambios opcionales del núcleo para identidad de Deployment, caducidad sin conexión y control TAP de VM. Ejecutar [16c](16c-namespace-isolation.md), [16h](16h-artifact-trust.md), [16i](16i-egress.md) y [16j](16j-agent-runs.md) en cada combinación admitida. Validar por separado ubicación multinodo de confianza y microVM sin confianza.
4. **Disponibilidad y escala.** Sustituir el registro de un escritor por un sistema transaccional antes de habilitar varios coordinadores activos. Demostrar adjudicaciones únicas y presupuestos compartidos durante conmutaciones, particiones de red, escritores obsoletos y versiones mixtas. Validar transporte y firmas poscuánticas por integración en todas las líneas.

## Despliegue y reversión

1. Hacer la comprobación previa en modo de solo lectura. Mostrar versiones, controles admitidos, dependencias ausentes, titularidad, estimaciones de recursos y concesiones propuestas. Registrar un espacio de nombres privado y una ruta de lectura, seguidos de la escritura sintética revisada. No incorporar implícitamente ninguna carga existente.
2. Hacer copias del registro, referencias de identidad, configuración, puntos de control de evidencias y claves de cifrado con custodia separada. Empezar por cambios de esquema legibles por versiones anteriores. Probar la versión nueva de forma limitada sin un segundo escritor activo. Invalidar escritores anteriores y comparar operaciones y saldos pendientes antes del cambio.
3. Para revertir, detener emisión y envíos, revocar autorizaciones temporales, terminar las cargas protegidas, conciliar efectos pendientes y exportar evidencias. Mantener restricciones del host hasta confirmar la parada de todas las cargas dependientes. Si un nodo es inaccesible, mantenerlo aislado y la retirada pendiente.
4. Restaurar una versión compatible en modo de recuperación. Avanzar la generación, rechazar credenciales anteriores y conciliar con comprobantes y puntos de control independientes antes de reabrir. Retener para revisión las operaciones sin evidencias completas. Para retirar, revocar credenciales y permisos RBAC, eliminar recursos de la extensión y por último liberar la configuración del puente. Conservar o destruir los datos según la política. Demostrar que la recuperación ordinaria del clúster, el DNS y el servicio independiente siguen funcionando.
