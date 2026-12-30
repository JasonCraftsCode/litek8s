# Especificación 17h · Panel de litek8s-actors

**Propuesta · 29 de diciembre de 2026** · [Contrato de actores](17-actor-extensions.md) · [Plan de implementación](17i-dashboard-implementation.md) · [Prototipo interactivo](../../specs/17-dashboard/index.html) · [Inglés](../../specs/17h-actor-dashboard.md)

**Una persona debe poder decidir qué detener para que pueda ejecutarse su próxima tarea.** Mostrar primero el trabajo, quién responde de él, cuánto cuesta y qué recursos liberaría al detenerlo. Permitir que esa misma persona investigue un problema de recursos hasta llegar a un Pod, una llamada concreta o una propuesta de cambio de configuración.

Distribuir la aplicación web progresiva (PWA) adaptable e instalable como archivos estáticos para cualquier servidor HTTPS de confianza. Permitir guardar direcciones de coordinadores e iniciar sesión en cada organización de forma independiente. Mantenerla utilizable en el navegador sin instalarla. La interfaz y la CLI usan la API autenticada del coordinador. La [especificación 17](17-actor-extensions.md) rige la identidad, la autoridad, las aprobaciones y los efectos. La [16t](16t-multiple-fleets.md) rige los límites entre flotas. Este diseño propone las interfaces que simula la demostración.

## Referencia visual

Abrir [index.html](../../specs/17-dashboard/index.html) en un navegador moderno local. Si el visor del repositorio muestra el código, descargar el archivo y abrirlo directamente. Incluye datos, estilos y scripts. Las acciones modifican la simulación en memoria. Recargar para restablecerla. La selección inicial es **Shop 8 → Directory → Map → Infrastructure → Document agent**, con **Usage** en **All storage** y **Capacity scope** en **win-02 · Node**.

| Pantalla de referencia | Qué reproducir |
| --- | --- |
| [Trabajo · escritorio](../../specs/17-dashboard/work.png) | Elementos en ejecución y sesiones a la izquierda. Estado, responsable de la ejecución, titular, acciones y consumo a la derecha. Detalles técnicos plegados al inicio. |
| [Bandeja de entrada · móvil, tema oscuro](../../specs/17-dashboard/mobile.png) | Una decisión cada vez. Destacar la cantidad modificada, las personas afectadas, los datos y quién paga antes de confirmar. Volver devuelve a la lista. |
| [Directorio · mapa y lecturas](../../specs/17-dashboard/map.png) | Ruta resaltada, recursos de nube asociados, objeto seleccionado, selector de ámbito, filas de recursos e historial de la métrica en una vista continua. |
| [Capacidad · resumen](../../specs/17-dashboard/capacity.png) | Alinear consumo, tendencia, reservas y capacidad restante por recurso. Abrir una fila para consultar el historial. Mantener accesibles las previsiones del equipo y el trabajo activo. |
| [Capacidad · Registros y métricas](../../specs/17-dashboard/retention.png) | [Abrir las reglas](../../specs/17-dashboard/index.html#recording). Probar disparadores, previsualizar eliminaciones y simular cómo la reserva de un Pod cambia el presupuesto. |

![Lista de trabajo con Document agent seleccionado, la acción de detener, el consumo y los enlaces a las dos vistas del mapa](../../specs/17-dashboard/work.png)

Usar el prototipo como referencia de diseño, vocabulario e interacción. Aplicar esta especificación si difieren los permisos, las plataformas o los datos simulados. Conservar los cuatro destinos y el orden del foco en todos los anchos. En móvil, pasar de lista a detalle, mostrar una ruta conectada del grafo y valores rotulados bajo cada recurso. Mantener visibles la organización y el destino activos. Permitir teclado y tacto, foco visible, temas claro y oscuro legibles, equivalentes textuales de los gráficos y anuncios de estado sin desplazar el foco. Probar a 320, 390, 728 y 1024 píxeles CSS.

## Un único espacio de trabajo

| Destino | Pregunta inicial | Detalles a petición |
| --- | --- | --- |
| **Inbox · Bandeja de entrada** | ¿Qué requiere mi atención? | Preguntas, solicitudes de acceso, aprobaciones, avisos de presupuesto, incidentes, funciones próximas a vencer y turnos de sesión. Mostrar quién puede revisar, plazo y resultado. |
| **Work · Trabajo** | ¿Qué se ejecuta y para qué sirve? | Iniciar trabajo autorizado. Agrupar ejecuciones, subagentes, servicios, Pods y sesiones por finalidad. Mostrar progreso, último resultado útil, inactividad, titular, ubicación, coste e impacto de detener. Si faltan datos de actividad, indicar que se desconoce. |
| **Directory · Directorio** | ¿Con quién y con qué puedo trabajar? | Mapa, tráfico de API, ubicaciones, actores y proveedores. Mostrar capacidades efectivas, motivos de bloqueo, quién puede ayudar y un enlace a Cambios. |
| **Capacity · Capacidad** | ¿Cuánto queda y cuándo podría agotarse? | Resumen, historial, distribución, dimensionamiento, copias de seguridad y registros y métricas. Explorar los consumidores y abrir sus detalles de trabajo sin perder la selección. |

Abrir Trabajo en una visita nueva. Un enlace de revisión abre la solicitud exacta tras comprobar el acceso. Conservar la organización activa, ubicaciones, actor o grupo, regla de inclusión, elemento seleccionado, métrica e intervalo al cambiar entre vistas compatibles o volver. Rotular las vistas más amplias, como **Tu bandeja · todos los actores** o **Infraestructura · todos los actores**. Explicar los cambios o la pérdida de una selección. Nunca sustituir en silencio un actor, una carga o el destino de una acción por otro con el mismo nombre.

### Organización e identidad

- El menú de cuenta muestra la identidad de inicio de sesión y la función en cada organización. Solo hay una organización activa. **Todas las ubicaciones** abarca únicamente sus flotas y conexiones directas autorizadas. Asociar cada organización a un contexto de inquilino verificado. Al cambiar, cerrar flujos y conexiones interactivas, descartar confirmaciones pendientes y borrar los datos visibles de la organización anterior. Recuperar solo preferencias autorizadas de nuevo. El cambio conserva el trabajo remoto y las operaciones ya enviadas.
- Configurar el acceso de personas independientemente del registro de agentes y servicios. Admitir registro local, un proveedor solo para personas con registros de litek8s-actors, un proveedor central para todos los tipos y combinaciones de registros de organización, flota y clúster. Asociar emisor y sujeto verificados o vínculos de carga a identificadores inmutables de actor del inquilino. Conservar autoridad emisora e ID externo. La identidad entre registros requiere una correspondencia explícita y verificada.
- En **Actores → Identidades**, separar origen del registro, permisos por ubicación y ejecución actual. Desambiguar nombres en selectores, mapas, aprobaciones y filtros de llamadas. Support de Studio y Support de Windows lab en Shop 8 tienen titulares, consumo y acceso independientes. Cambiar a la demostración de solo lectura Northwind para ver una identidad Support con dos permisos. Contar cada identidad y cada carga distinta una vez.
- **Actores → Supervisión** distingue la jerarquía, la titularidad, la delegación, el control de la ejecución y la gestión compartida temporal. **Grupos** muestra miembros y mandatos. Trabajo, Directorio y Capacidad permiten filtrar por actor individual, subactores, actores bajo su titularidad, funciones compartidas o grupo. Seguir solo la relación elegida, contar una vez las rutas solapadas e indicar qué se incluye. La jerarquía y la pertenencia por sí solas no conceden acceso.
- Cada agente o servicio registrado tiene exactamente un titular humano verificado y responsable. El traspaso exige autoridad vigente y aceptación del sucesor en una sola revisión. Conservar la atribución y suspender el trabajo dependiente si el titular deja de ser válido. Restringir por separado los tipos de actor en traspasos y gestión compartida. La especificación 17 solo permite a personas aceptar la titularidad. Una persona, agente o servicio puede recibir funciones de gestión explícitas, revocables y con caducidad si la política lo permite. Nunca sustituir al titular por un gestor. Ver [supervisión](17f-actor-oversight.md).

### Ubicaciones y mapas

**Conectar una ubicación** verifica identidad, confianza, capacidades, conectividad y acceso a la flota o sede directa antes de guardar el vínculo. Admitir varios gestores de flota, clústeres independientes y máquinas solo de inventario. Distinguir último contacto, revisiones deseadas y observadas, desconexión, datos desactualizados, falta de soporte, denegación y fallo. Deduplicar por identidad verificada un clúster accesible directamente y mediante una flota. Mostrar conflictos entre responsables de escritura antes de ofrecer cambios.

**Infraestructura** sigue flota → clúster → nodo → Pod. Una conexión directa puede empezar más abajo. Mostrar qué cuenta de nube, red, máquina virtual o disco aloja el recurso y qué base de datos, depósito o API utiliza. **Vínculos de actores** sigue titular, supervisor, gestor o responsable de ejecución → actor → Pod o sesión → nodo y dependencias. Rotular las relaciones. Nunca deducir la titularidad de la ubicación. Ambos mapas ofrecen el mismo selector **Usage**, filas de recursos y **Capacity scope**. Seleccionar un objeto actualiza el inspector. Elegir una métrica actualiza el grafo, la fila resaltada y el gráfico de detalle correspondiente. Mantener enlaces a la carga, el actor, las llamadas, las copias y el historial.

## Lecturas actuales y ámbito de capacidad

**Current** mide el trabajo seleccionado. **Capacity scope** elige el conjunto de recursos que proporciona **Free** y **Total**. Cambiarlo mantiene el trabajo seleccionado y su historial. Para un Pod, usar su nodo por defecto. Para un nodo, clúster o flota, usar el propio elemento. Para cargas de actores, elegir el menor ámbito común autorizado. Ofrecer niveles superiores aplicables y los límites propios de un único Pod. Si solo hay una opción, mostrarla como texto. Entre conjuntos independientes, separar las filas o rotular expresamente la suma de conjuntos compatibles. La suma de una flota no garantiza que un Pod quepa en un nodo concreto.

Usar el mismo diseño de fila para CPU, memoria, almacenamiento con desglose temporal y duradero, GPU, NPU, ancho de banda entrante y saliente, solicitudes de API y tokens de modelos. Incluir unidad y hora de observación. La barra y su leyenda distinguen **Actual**, **Otro trabajo**, **Reservado sin usar** y **Libre**. Mantener seleccionables el gasto, tráfico conjunto, errores y advertencias aunque no haya una capacidad asociada. Nunca convertir un umbral de alerta en límite.

![Mapa del Directorio con Document agent en Windows lab y win-02, sus dependencias de nube y el desglose de 128 GiB](../../specs/17-dashboard/map.png)

### Reglas de contabilización

Usar una observación autorizada por conjunto de recursos, métrica, unidad e intervalo. Vincular muestras a identificadores estables y ubicaciones válidas en ese momento. Para un conjunto aditivo, `T` es el total asignable, `U` todo el consumo, `C` el consumo seleccionado e `I` la capacidad reservada sin usar que no está disponible para trabajo nuevo. Mostrar otro trabajo como `U − C` y el saldo como `T − U − I`. Si es negativo, indicar el exceso y cero libre. Nunca calcular lo libre solo con la selección visible.

Usar la disponibilidad y las reglas del proveedor cuando las comunique. En la reserva conjunta del ejemplo, `I = max(0, reservado − U)`. Para reservas exclusivas, sumar la parte sin usar de cada asignación. Descontar las reservas del sistema una vez. Distinguir inactividad física, margen de planificación y cuota si se rigen por reglas distintas. Si el desglose no cuadra, señalar datos incompletos y mostrar los valores conocidos. Nunca deducir por resta el uso de inquilinos ocultos. Omitir agregados que lo revelen. Una lectura ausente, un recurso sin soporte y el consumo cero son estados distintos.

| Recurso | Interpretación |
| --- | --- |
| CPU y memoria | Núcleos y GiB usados, solicitudes efectivas, límites configurados y capacidad asignable según [16b](16b-node-resources.md). Mostrar por separado los totales de solicitudes y límites e indicar límites ausentes. En **Pod limits**, mostrar **Room**, el margen hasta el límite configurado, y **Limit**. Ese margen no garantiza la ubicación. |
| Almacenamiento | Contar cada sistema de archivos y volumen reclamado una vez. Separar bytes medidos, espacio reservado y límites de las solicitudes de volumen. Sumar temporal y duradero solo con bases compatibles. Los volúmenes retenidos siguen contabilizados tras detener. Mantener como compartido lo que no pueda atribuirse. |
| GPU y NPU | Mostrar dispositivos o particiones compatibles asignados, libres y totales. Separar porcentaje de actividad e historial. Un dispositivo exclusivo inactivo sigue asignado. Mostrar utilización solo cuando exista telemetría. |
| Red, API y modelos | Separar sentidos de red en bytes por tiempo, solicitudes por intervalo y tokens por intervalo. Comparar ventanas y reinicios equivalentes. Contar cada cuota compartida una vez. Separar margen de tasa, concurrencia, saldo de tokens y dinero restante. |
| Gasto e incidencias | Distinguir estimaciones, cargos liquidados y retenciones pendientes, moneda, pagador y revisión de precio. Separar errores, advertencias y operaciones afectadas de los intentos individuales. Evitar duplicar cargos de modelo ya incluidos en otro precio. |

Para añadir un recurso, registrar su clave, etiqueta, unidad, ámbito, regla de agregación, fuente de capacidad e historial disponible. La misma definición alimenta ambos menús Usage, las lecturas, el historial y las etiquetas accesibles. Por ejemplo, un nodo puede comunicar una NPU asignada sin sensor de utilización. Mostrar la asignación y marcar el porcentaje como no disponible.

**Caso de referencia.** Seleccionar Document agent y Storage. Cambiar de ámbito solo modifica las últimas columnas. Las cifras están en GiB. El clúster Windows lab tiene un nodo que envía datos.

| Ámbito de capacidad | Actual | Otro trabajo | Reservado sin usar | Libre o margen | Total o límite |
| --- | ---: | ---: | ---: | ---: | ---: |
| Pod limits | 12 | — | — | 12 | 24 |
| win-02 · Nodo | 12 | 46,5 | 35,5 | 34 | 128 |
| Windows lab · Clúster | 12 | 46,5 | 35,5 | 34 | 128 |
| Compute · Flota | 12 | 46,5 | 35,5 | 418 | 512 |

El Pod usa 3 GiB temporales y 9 GiB duraderos. Detenerlo libera una reserva temporal de 4 GiB y una GPU. Se mantiene la solicitud duradera de 16 GiB. Tras confirmar la limpieza, win-02 muestra 55,5 GiB usados, 90 GiB reservados y 38 GiB libres. La NPU y la sesión de escritorio no se ven afectadas.

### Historial, previsiones y dimensionamiento

- Ofrecer intervalos predefinidos y **Desde / hasta** con zona horaria, resolución, retención, lagunas y cobertura. Guardar instantes UTC e intervalos semiabiertos. Identificar claramente las lecturas actuales al explorar el pasado. Usar segundos, minutos u horas según disponibilidad. Alinear días, semanas, meses y años típicos por posición en el calendario local del intervalo. Mostrar cuántas observaciones contribuyen, incluidos cambios de horario y periodos incompletos.
- Ofrecer cronología y distribución para cada métrica compatible. Agregar lecturas simultáneas antes de calcular el pico del ámbito. Usar medias ponderadas por tiempo para medidas instantáneas y diferencias que tengan en cuenta reinicios para contadores. Mostrar media, pico y hora, desviación estándar, mediana, p95, p99 y el 80 % central. Priorizar distribuciones empíricas. Un ajuste lognormal opcional debe indicar muestras positivas, ceros, exclusiones y calidad del ajuste.
- Separar historial observado y proyecciones. Indicar referencia, horizonte, incertidumbre y próximo reinicio. Estimar el agotamiento del presupuesto a partir del saldo y consumo neto, y el del almacenamiento según el crecimiento neto. Para recursos variables, proyectar cruces de umbral. Omitir la estimación cuando falte cobertura o tendencia suficiente. Abrir los consumidores probables desde el aviso.
- Recomendar solicitudes y límites de CPU y memoria a partir de ejecuciones comparables. Mostrar cobertura, percentiles, picos, margen, limitación de CPU, agotamiento de memoria, valores actuales y propuestos e impacto sobre la ubicación. Abstenerse si las muestras son escasas, están limitadas o son incompatibles. Previsualizar, revisar y exportar los cambios. Nunca aplicar una recomendación en silencio.

El prototipo ilustra una política de dimensionamiento que usa el p95 de CPU y el p99 de memoria para las solicitudes y el mayor entre el pico y el uso actual para los límites. El margen inicial de la solicitud es del 20 %. El límite debe cubrir la solicitud propuesta. Tratar estos valores como parámetros de prueba. Publicar la política efectiva, los criterios de selección de muestras y el redondeo con cada recomendación. Dirigir el cambio a la plantilla que controla la carga para que los Pods de reemplazo hereden la configuración revisada.

## Operación del sistema

**Revisar y actuar.** Separar responder una pregunta, compartir acceso y aprobar una operación exacta. Mostrar cambios, iniciador, titular, destino, destinatario de datos, efecto acumulado, pagador, coste máximo, vencimiento y reversibilidad. Mantener revisión independiente y posibilidad de corrección. Explicar denegaciones en lenguaje sencillo. Vincular incidentes a [rutas de notificación](17g-notification-routes.md) y evidencias. Si falta el comprobante, mantener el resultado pendiente y la retención intacta.

**Acciones sobre cargas.** Ofrecer Detener, Eliminar y Mover sobre el trabajo o Pod elegido. Mostrar respuesta del controlador, subagentes, sesiones, datos conservados o perdidos, liberación estimada, cargos pendientes e interrupción prevista. Detener un servicio puede reducir sus réplicas a cero. Eliminar un Pod puede provocar su reemplazo. Confirmar sobre el estado actualizado y distinguir resultados pendientes, bloqueados, parciales, desconocidos y verificados. Actualizar la capacidad libre solo al observar la liberación.

**Mover.** Dentro de la organización activa, previsualizar un destino de otro clúster o flota. Volver a validar permisos de ambas sedes, vínculo del actor, sistema, arquitectura, imagen, aislamiento, localidad, dependencias, almacenamiento, ancho de banda, coste y capacidad. Explicar incompatibilidades. Usar un plan compatible de reinicio, punto de control o migración. Impedir escrituras del origen, verificar el destino antes de liberar el origen y conciliar un traspaso incierto antes de reintentar o revertir. Ver [16r](16r-migration.md). Un nombre coincidente nunca transfiere autoridad.

**Sesiones.** Un nodo puede ejecutar Pods y ofrecer sesiones interactivas simultáneamente. Descubrir por nodo y por separado inventario, despliegue, consola, escritorio compartido, observación, entrada, cola y recursos exclusivos. Aplicar la [validación de plataformas](16s-platforms.md) a Linux, Windows, macOS y FreeBSD. El nodo decide qué combinaciones funcionan. Mostrar participantes, quién controla, vigencia de la reserva y turno siguiente. Varios actores pueden colaborar. Reservar solo recursos en conflicto, como teclado y puntero. El nodo concede, vence, invalida y libera cada reserva, también al desconectar. Indicar si no admite colas. Salir de una sesión conserva los Pods independientes. Ofrecer detalle de contenedores y procesos solo con telemetría autorizada. Evitar sumar lecturas de procesos, contenedores y Pods entre sí.

**Tráfico de API.** Desglosar cada ámbito autorizado por servicio de destino, endpoint, API o método, actor llamante, nodo, Pod, sesión, estado, tipo de fallo y tiempo de espera agotado. Separar bytes entrantes y salientes, latencia, volumen, errores, advertencias, uso de modelos y gasto por resultado. Enlazar llamadas conservadas con intentos, operaciones y comprobantes. Registrar por defecto metadatos de fallos depurados, incluidas expiraciones, donde se permita. Acotar retención, muestrear éxitos e indicar cobertura y descartes. Los totales pueden superar el detalle conservado. Excluir de los registros predeterminados instrucciones al modelo, cuerpos, credenciales y cabeceras sensibles.

**Cobertura.** Empezar por rutas registradas de Agentgateway. Distinguir solicitudes de la pasarela, llamadas del coordinador y operaciones liquidadas. Mostrar qué fuentes contribuyen a cada desglose. Enlazar una llamada con una ejecución solo mediante una asignación verificada. Indicar las dimensiones no disponibles.

### Registros y métricas

En **Capacidad → Registros y métricas**, permitir a los administradores elegir litek8s o litek8s-actors y configurar cuándo registrar, qué incluir y cuánto tiempo conservar los datos. Enlazar desde un fallo de tráfico directamente a su regla de registro. Mostrar antigüedad y almacenamiento máximos por disparador o nivel de métricas. Ofrecer presupuestos automáticos y fijos con los [ajustes y reglas de presión de 17j](17j-telemetry-retention.md). Si se agota el tiempo de espera, el resumen puede durar siete días y los detalles de depuración solo seis horas.

Mostrar juntos los límites configurados y efectivos, el espacio protegido para Pods y mantenimiento, el uso actual, la observación más antigua disponible, los descartes y el resultado de la última limpieza. Explicar cada reducción. Antes de aplicar un límite menor, previsualizar los datos que caducarían. Distinguir fuentes no admitidas y de solo lectura. Al cerrar la PWA continúan el registro y la limpieza.

### Otras operaciones

**Copias y proveedores.** Mostrar volúmenes, carpetas y archivos seleccionados, exclusiones, destino, calendario, último éxito, punto de recuperación, retención, fallos y última prueba de restauración. Distinguir datos duraderos sin protección de espacio temporal. Autorizar la restauración por separado. Incorporar extensiones de nube por fases, empezando por descubrimiento de solo lectura a través de la sede o coordinador correspondiente. Después, admitir planes tipados para AWS, GCP, Azure y otros proveedores, incluidas máquinas virtuales, redes, PostgreSQL gestionado y almacenamiento de objetos. Exponer dependencias, coste, bloqueos y opciones de reversión antes de aprovisionar.

**Cambios.** Distinguir estado observado, deseado y propuesto. Mostrar diferencias por campo, recursos afectados y procedencia de cambios manuales, desviaciones, dimensionamiento, copias y ajustes de proveedor. Exportar los cambios declarativos seleccionados como parche revisable contra un archivo y una revisión base identificados. Usar identificadores estables de recursos y referencias a secretos. Marcar correspondencias no admitidas y acciones solo de ejecución. Excluir de la infraestructura como código las aprobaciones, reservas temporales de control, credenciales y gastos. Separar los estados de exportación, integración en el repositorio, aplicación y convergencia verificada.
