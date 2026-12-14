# Especificación 16 · Gestión de flotas, servicios y cargas aisladas

**Borrador para debatir.** Basado en `a444c19e`. Los perfiles y flujos de trabajo son propuestas. Se conservan los valores predeterminados. La [especificación 15](15-bundled-microvm-pods.md) describe cómo implementar las máquinas virtuales (VM).

**Objetivo.** Permitir que los operadores combinen herramientas de mantenimiento independiente para mantener al día flotas heterogéneas y ejecutar con seguridad tareas de usuarios, agentes y servicios de nube. Deben poder ver qué se ejecuta y dónde, por qué se eligió cada destino y qué actualizaciones requieren atención. Mostrar cuándo confirmó su estado por última vez una sede desconectada.

**La portabilidad es un objetivo central.** Un equipo debe poder compilar una aplicación una sola vez, ejecutarla en una máquina de desarrollo o una LAN sin una cuenta de nube y desplegarla en una nube propia o en cualquier proveedor que ofrezca máquinas adecuadas. Partir de capacidad de cómputo, almacenamiento y acceso a la red. Elegir los servicios gestionados con independencia del proveedor de máquinas. Exigir una [vía de retorno probada con los datos](16r-migration.md#una-aplicación-en-distintos-entornos) antes de declarar portable una configuración.

**Papel de litek8s.** Ofrecer una implementación ligera de Kubernetes para una sede. Un equipo puede usar litek8s por sí solo, conectarlo con sus propias herramientas o elegir un conjunto de opciones predeterminadas ya probado. Una flota también puede incluir otras distribuciones de Kubernetes y máquinas sin Kubernetes. Al sustituir litek8s en una sede, el resto de la flota debe seguir funcionando.

Empezar con una máquina. Añadir un clúster local cuando varias máquinas necesiten compartir planificación y disponibilidad. Agrupar clústeres independientes y máquinas en una [flota](16t-multiple-fleets.md) cuando compartan políticas de despliegue o mantenimiento. Una flota puede abarcar varias redes sin conectar cada máquina con todas las demás ni compartir el cuórum del plano de control entre sedes. La gestión de flotas es opcional. Una instalación autónoma debe poder arrancar, funcionar y recuperarse por sí sola.

El equipo de la aplicación se ocupa de las reglas de negocio, el modelo de datos, las migraciones de esquema y el comportamiento exigido al almacenamiento. Usar el mismo digest de imagen y los mismos manifiestos base de Kubernetes en todos los entornos. Los operadores configuran los destinos, identidades, clases de almacenamiento y exposición pública de cada entorno. Preferir protocolos y herramientas existentes para ejecutar la aplicación en otra distribución de Kubernetes sin un SDK de litek8s. Una instalación recomendada fija versiones compatibles y documenta cómo retirar o sustituir cada pieza. Las funciones desactivadas no añaden suscripciones, procesos ni sondeos.

## Qué obtiene quien opera el clúster

| Uso | Punto de partida | Añadir solo cuando haga falta |
| --- | --- | --- |
| Desarrollo local o en la LAN | Clúster de desarrollo actual, crun en Linux, DNS y registros integrados | Caché del registro, entrada desde la LAN o acceso remoto privado |
| Tarea de usuario | Una ejecución autorizada en una máquina compatible con plazo y resultados explícitos | Uso solo en periodos de inactividad, restricciones de ubicación de datos o espacio de trabajo temporal |
| Vista previa o CI | Un espacio de nombres por ejecución, plazo, cuotas y limpieza automática | Nombre de host temporal, VM dedicada para compilaciones sin confianza y permiso breve de publicación solo tras la aprobación |
| Sesión de agente | Un Job, una VM dedicada, una identidad de carga de trabajo y salida restringida | Contenedores auxiliares en el mismo Pod, conservación explícita del espacio de trabajo y control manual |
| Autoservicio de aplicaciones | De una solicitud o alerta a una vista previa privada con datos sintéticos y acciones simuladas | Guardar un ajuste permitido, pedir revisión de código o desplegar una corrección autorizada |
| Servidores de preproducción y producción | Mismo digest de imagen y política durante la promoción, Deployment, Service, sondas de disponibilidad y copias de seguridad | VM dedicada para cargas expuestas, entrada replicada, plano de control de alta disponibilidad y almacenamiento en dominios de fallo independientes |

Estas opciones se pueden combinar. Por ejemplo, desde un Mac se podría ejecutar una vista previa de confianza en local o enviar el mismo Job a un nodo remoto con KVM. Si falta el aislamiento solicitado, explicar por qué no puede iniciarse el Job. Nunca reducir el aislamiento de forma implícita.

## Límites propuestos entre proyectos

**litek8s se ocupa de un clúster.** El operador debe poder crearlo, ejecutar cargas aisladas, inspeccionarlo, actualizarlo y recuperarlo aunque el gestor de flotas y todos los servicios de IA estén desconectados. Un clúster puede abarcar varias redes. Su alcance lo determinan los recursos que gobierna, independientemente de su ubicación.

Conservar la distribución en un solo binario. La [CLI](../../../src/cli.rs) ya inicia las herramientas de desarrollo, la interfaz de terminal y MCP como comandos separados. Mantenerlos en este proyecto junto con la instalación por SSH, los archivos de clúster y la API compatible con Docker. Medir el coste de cada modo activo. Un monitor OCI o un auxiliar del sistema invitado puede tener ejecutable y ciclo de actualización propios y seguir formando parte de la distribución de litek8s.

### Qué debería implementar litek8s

| Área | Responsabilidad de litek8s | Delegar mediante una interfaz pública |
| --- | --- | --- |
| Integridad y ciclo de vida del clúster (16a–16f, 16s) | API, estado, alta disponibilidad, controladores, planificación, aislamiento de espacios de nombres, límites de recursos, actualización del clúster, desalojo seguro y disponibilidad. Validar cada plataforma de cliente y nodo admitida. | Un gestor de máquinas elige versiones del sistema, ventanas de mantenimiento y reinicios. Debe respetar las comprobaciones de desalojo y capacidad. |
| Almacenamiento y recuperación (16e, 16l, 16r) | Integración CSI, volúmenes locales, exportación y restauración del plano de control, claves de arranque y recuperación con la API caída. | Controladores de almacenamiento, copias de aplicaciones, retención externa y simulacros programados de restauración. Publicar los requisitos de consistencia y verificar juntos una restauración completa. |
| Ejecución de cargas (15, 16g–16j) | El [gestor del Pod](../../../src/kube/agent/pod.rs) aplica las restricciones de asignación y controla el ciclo de vida del entorno aislado, la identidad, los límites, la cancelación y la limpieza mediante la [interfaz de runtime](../../../src/kube/agent/runtime.rs). Verificar los artefactos al admitirlos y usarlos. | Los proveedores de runtime y los monitores implementan la ejecución. Una herramienta de flujos de trabajo traduce tareas a Jobs y gestiona el historial de intentos, las aprobaciones, los presupuestos de modelos y los efectos externos. |
| Conectividad (16i, 16n, 16o) | Descubrimiento de servicios, rutas de Pods, topologías WireGuard opcionales, aplicación de políticas en el host y reparto de responsabilidades entre controladores sin solapamiento. Denegar tráfico restringido si falla la pasarela requerida. | Los controladores CNI y de nube, los clientes de túneles y las pasarelas gestionan las API de proveedores, las reglas de entrada, las credenciales de destino y los límites de solicitudes. |
| Visibilidad de aplicaciones (16m) | Mantener registros, métricas y alertas locales con límites, y una vista de la aplicación y sus revisiones autorizada por espacio de nombres. Exponer identidades de recursos, marcas temporales y estado de salud. | Recolectores externos, almacenamiento a largo plazo, consultas entre flotas y gestión de incidentes. La pérdida de un panel debe dejar intactas la aplicación de políticas y la recuperación. |

Partir de los [ajustes de integración](../../../src/integrations.rs) existentes para seleccionar responsables. Asignar un único escritor por recurso o campo. La caída de un proveedor puede bloquear una carga dependiente. Nunca debe reducir el aislamiento de forma implícita ni impedir la recuperación de recursos ajenos.

### Dos candidatos a proyectos independientes

1. **Gestión de flotas (16q, 16t).** Gestionar inventario, asignación entre sedes, políticas de actualización, tandas de despliegue y reconciliación tras desconexiones. Admitir otras distribuciones de Kubernetes y máquinas que solo necesiten mantenimiento. Aprovechar los gestores de máquinas y las herramientas GitOps existentes. Empezar por un planificador de solo lectura que explique qué destinos son aptos en dos inventarios. Cada clúster conserva la decisión final de planificación y admisión.
2. **Mantenimiento de aplicaciones (16u, partes de 16j y 16p).** Convertir un aviso o una alerta en una prueba reproducible, una vista previa, una revisión y una publicación verificada. Empezar con una aplicación y un clúster, sin depender de una flota. La aplicación aporta datos de prueba y reglas de negocio. Herramientas independientes de aprobación y entrega controlan los cambios en producción. El modelo, el ejecutor y el gestor de incidencias se pueden sustituir por separado.

Crear prototipos de ambos como clientes de interfaces documentadas. Probar el planificador de flotas sin litek8s y el mantenimiento de aplicaciones sin el planificador. Publicar una versión independiente cuando haya usuarios del prototipo que necesiten instalarlo o actualizarlo por separado. Usar una plantilla de Job y una biblioteca cliente para solicitar entornos aislados hasta que varios consumidores demuestren la necesidad de un servicio.

### Qué empaquetar y probar

**Mantener perfiles opcionales de instalación (16k–16p, 16r).** Partir del [ejemplo de plataforma](../../../examples/platform/README.md). Separarlo en recetas que se puedan elegir de forma independiente para secretos, registro OCI, copias, observabilidad, entrada, salida, Git, CI y entrega. Fijar versiones e incluir una estimación de consumo, recursos sin conexión, comprobaciones de salud y guía de salida. Permitir adoptar un servicio existente o gestionado desde el primer arranque. Los perfiles pueden distribuirse aquí como manifiestos y pruebas sin añadir un gestor de paquetes residente.

**Cuándo crear algo nuevo.** Probar primero una implementación existente con un criterio de aceptación concreto. Si solo cambia la configuración, publicar una receta. Si difieren las interfaces, añadir un adaptador pequeño. Una carencia justifica crear una herramienta cuando tiene un responsable claro, usuarios propios y una forma de demostrar que sustituirla conserva el comportamiento acordado.

**Regla de sustitución.** Documentar la interfaz pública mínima entre cada par de herramientas. Preferir una API o formato de archivo existente. Cuando sea necesario traducir, hacerlo en un adaptador opcional. Cada herramienta controla sus datos y su ciclo de versiones. Evitar bases de datos privadas compartidas, intermediarios obligatorios y un runtime universal de complementos. Aplicar las [comprobaciones de interoperabilidad](16k-service-lifecycle.md) y las [pruebas de migración](16r-migration.md) a las herramientas recomendadas, incluidos el gestor de flotas y el orquestador de la sede.

Usar el perfil compatible más pequeño que cumpla las garantías solicitadas. Proponer para el orquestador en reposo un objetivo de 20 MiB, un máximo de 30 MiB y menos del 1 % de un núcleo de CPU por nodo. Publicar aparte el consumo total con auxiliares, servicios e invitados. Comprobar experimentalmente la hipótesis de crecimiento casi lineal con el trabajo activo. Por ejemplo, la malla mantiene relaciones por cada par de nodos.

## Especificaciones de implementación

Cada borrador indica la primera entrega, las pruebas de aceptación y el código relevante. Las dependencias indican qué comportamientos verificar juntos. Una herramienta existente puede satisfacer una dependencia si supera las mismas pruebas. Las pruebas y prototipos pueden comenzar antes. La especificación 15 define el backend de VM y la 16j su uso por un agente. Mantener visibles las [limitaciones actuales de seguridad](14-security-status.md) hasta validar cada combinación afectada.

| Borrador | Primer resultado | Depende de |
| --- | --- | --- |
| [16a · Pruebas de capacidad y escalabilidad](16a-capacity-benchmarks.md) | Medir el coste en reposo y el primer cuello de botella. | — |
| [16b · Capacidad y presión de los nodos](16b-node-resources.md) | Unificar planificación, cuotas y límites del nodo. | 16a |
| [16c · Aislamiento de espacios de nombres](16c-namespace-isolation.md) | Probar el aislamiento de dos aplicaciones homónimas. | 16b |
| [16d · Compatibilidad entre versiones](16d-release-compatibility.md) | Definir las versiones que permiten actualizar y volver atrás. | — |
| [16e · Copias, restauración y CSI](16e-recovery.md) | Recuperar una aplicación con estado tras perder un disco. | 16d |
| [16f · Actualizaciones graduales](16f-rolling-upgrades.md) | Sustituir un servidor y reiniciar un nodo de forma segura. | 16d, 16e |
| [16g · Ciclo de vida de los monitores OCI](16g-oci-monitors.md) | Actualizar el agente sin interrumpir un contenedor. | 16a, 16d |
| [16h · Confianza en artefactos e imágenes](16h-artifact-trust.md) | Verificar artefactos y autorizar el uso de imágenes en caché. | 16c, 16d |
| [16i · Identidad de cargas, salida y DNS](16i-egress.md) | Invocar una API autorizada sin revelar la clave. | 16c |
| [16j · Ejecuciones aisladas de agentes](16j-agent-runs.md) | Limitar un Job en una VM y recuperar un intento interrumpido. | 16b, 16c, 16h, 16i, 15 |
| [16k · Servicios opcionales e instalación sin red](16k-service-lifecycle.md) | Adoptar o instalar un servicio sin ciclos de dependencias. | 16d, 16h |
| [16l · Secretos y registro OCI](16l-secrets-registry.md) | Rotar un secreto y descargar una imagen privada tras un arranque en frío. | 16e, 16k |
| [16m · Observabilidad de aplicaciones](16m-app-observability.md) | Pasar de una alerta a la revisión y registros afectados. | 16a, 16c |
| [16n · Rutas de Pods y pasarelas WireGuard](16n-pod-routing.md) | Conectar dos sedes y conmutar la pasarela. | 16a, 16c |
| [16o · Controladores de nube y entrada](16o-cloud-ingress.md) | Actualizar un túnel y comprobar responsabilidades sin solapamientos. | 16c, 16k |
| [16p · Git, compilaciones y entrega](16p-delivery.md) | Promover un digest verificado de la vista previa a producción. | 16j, 16l |
| [16q · Flota y operación sin conexión](16q-fleet.md) | Coordinar actualizaciones del sistema y reconectar una sede aislada. | 16f, 16h |
| [16r · Migración de proveedores y Kubernetes](16r-migration.md) | Ensayar la transferencia, la salida y la reversión con datos reales. | 16c, 16e, 16k |
| [16s · Validación por plataforma](16s-platforms.md) | Publicar resultados separados de clientes, invitados y nodos. | 16d |
| [16t · Gestión de varias flotas](16t-multiple-fleets.md) | Seleccionar sedes aptas, prever cambios y observar un despliegue en flotas independientes. | 16c, 16q |
| [16u · Autoservicio y mantenimiento de aplicaciones](16u-application-maintenance.md) | Reproducir un fallo y probar una función sin afectar a clientes reales. | 16j, 16m, 16p |

## Entrega y comprobaciones comunes

Empezar con 16a y 16d. Registrar el consumo actual y preparar una prueba de actualización antes de modificar el cálculo de recursos o los datos en disco. En paralelo, alimentar la vista previa de asignación de solo lectura de 16t desde dos fuentes de inventario independientes. Sustituir una fuente sin modificar el planificador. Aplicar cada uno de los cuatro hitos al producto o perfil que ofrece esa función. Una versión de litek8s debe conservar sus interfaces y combinaciones admitidas. Puede publicarse sin esperar a que estén listos los proyectos de flotas o mantenimiento de aplicaciones.

1. **Producción.** Desplegar el mismo servicio con estado en dos espacios de nombres aislados. Provocar presión en un nodo, restaurar una aplicación en un host limpio, respetar el presupuesto de interrupción, actualizar un nodo de trabajo y reemplazar un miembro del plano de control. Verificar que la otra aplicación siga disponible y sus datos sean privados. Cubrir 16a–16f.
2. **Agente.** Ejecutar un Job con plazo limitado en VM dedicada, invocar una API autorizada sin exponer credenciales, perder la respuesta, desconectar el nodo y cancelar la ejecución. Comprobar que se respeta el presupuesto y hay un único efecto externo pese al reintento. Verificar limpieza y denegación de acceso tras la revocación. Cubrir 15, 16b–16c y 16h–16j. Validar 16g por separado.
3. **Flotas.** Ejecutar una tarea de usuario, un agente aislado y un servicio replicado en dos flotas con permisos independientes. Actualizar un grupo piloto, desconectar una sede y recuperarse de una versión defectuosa. El operador debe ver el impacto, distinguir los informes desactualizados y detener el despliegue sin interrumpir los servicios locales sanos. Cambiar de gestor de flota con un servicio en marcha. Verificar que el gestor anterior ya no puede emitir cambios. Cubrir 16q y 16t en las plataformas aptas de 16s.
4. **Autoservicio.** Sin acceso a internet, permitir que una usuaria pruebe y guarde un cambio permitido en un informe. Transferir un error de cálculo a un desarrollador junto con una prueba que falla. Verificar la corrección en un grupo piloto y comunicar el resultado. Cubrir 16u sin exigir gestión de varias flotas.

Empaquetar y sustituir los servicios uno a uno. Aplicar 16k y 16r a cada paquete, con instalación sin conexión y guía de salida. Validar 16l–16p en las combinaciones afectadas. Aplazar invitados compartidos, reservas de VM listas y adaptaciones nativas hasta conocer el aislamiento y los costes de recursos y mantenimiento.

**Evidencias de publicación.** Adjuntar revisión, hashes de compilación, versiones compatibles, perfil del host, variación de consumo, pruebas de éxito y denegación, recuperación y último paso seguro de reversión. Marcar como no probado lo que carezca de evidencia. Conservar instalaciones existentes, evitar nuevas dependencias permanentes con la función desactivada y documentar la migración en ambos sentidos. Publicar comandos exactos y limitaciones en inglés y español. Separar el estado de implementación de estas propuestas.

**Futura gestión de múltiples inquilinos.** Identificar la propiedad, cachés, registros, presupuestos y limpieza por clúster, UID de espacio de nombres e identidad de carga. Probar la eliminación y reutilización de nombres. Aplazar API de inquilinos, facturación y garantías de aislamiento entre inquilinos.

Para cada cambio, repetir las pruebas unitarias y de integración afectadas, la suite de compatibilidad predeterminada y las [comprobaciones de conformidad](13-conformance-status.md) aplicables. Publicar las combinaciones admitidas, los costes con las funciones desactivadas y pruebas de reversión con cada versión.
