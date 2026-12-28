# Especificación 16r · Migración de proveedores y Kubernetes

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16c](16c-namespace-isolation.md), [16e](16e-recovery.md), [16k](16k-service-lifecycle.md)

Las [pruebas de migración](../spec16-qualification.md) copian imágenes identificadas por digest entre registros autenticados en ambos sentidos y recuperan el volumen de una aplicación junto con los datos cifrados del plano de control en un segundo host. Faltan las firmas multiplataforma, la conmutación del tráfico real y la migración entre proveedores de almacenamiento.

## Una aplicación en distintos entornos

Usar un servicio de pedidos como prueba de portabilidad. Guarda pedidos y notificaciones pendientes en PostgreSQL, almacena las facturas PDF por clave de objeto y envía un recibo mediante un servicio de entrega configurable. Conservar las reglas de pedidos, migraciones de esquema, digest del índice de imágenes OCI y manifiestos base de Deployment y Service. Guardar las claves de objeto con independencia de los nombres de bucket y las URL públicas.

| Entorno | Configuración para esta prueba | Qué demostrar |
| --- | --- | --- |
| Máquina de desarrollo | PostgreSQL local, almacén local compatible con S3, captura de correo y SMS, acceso por localhost | Tras precargar los artefactos, hacer un pedido y recuperar la factura sin internet ni credenciales de nube. |
| LAN privada | Host independiente, volúmenes persistentes, DNS privado y ruta interna | Una segunda máquina puede usar el servicio. Reiniciar el host y comprobar el pedido, la factura y las restricciones de acceso. |
| Nube propia | Clúster independiente, servicios de datos autogestionados y copias fuera del host | Recuperar la aplicación en máquinas nuevas sin el clúster original ni una API de nube pública. |
| Nube pública | Empezar con máquinas virtuales genéricas y la configuración de nube propia. Cambiar después, uno a uno, la base de datos, el bucket, el acceso público y la mensajería. | Mostrar los cambios de configuración que exige cada sustitución. Repetir las mismas pruebas de aceptación tras cada cambio. |

Incluir la configuración de cuentas, permisos, reglas de red y aprovisionamiento de servicios del proveedor en las instrucciones de despliegue de cada entorno. Aceptar destinos existentes y credenciales de alcance limitado. Usar clientes estándar para servicios compatibles y un adaptador sustituible cuando difiera el comportamiento. Enumerar cada extensión de proveedor necesaria, la función que aporta, su alternativa y el coste de salida. Bloquear la ruta si no se puede conservar una garantía necesaria.

### Traer los datos de vuelta

1. **Preparar.** Usar pedidos sintéticos. Restaurar una exportación lógica de la base de datos en el destino y copiar los objetos. Comprobar extensiones, roles, esquema, valores de secuencias, metadatos de objetos y sumas de verificación. Verificar que cada pedido corresponde a la factura correcta. Incluir un pedido con recibo pendiente.
2. **Transferir.** Pausar las escrituras y los envíos, conciliar los envíos pendientes y sincronizar los cambios finales hasta un punto de recuperación común. Permitir un único escritor y un único emisor. Probar el destino de forma privada antes de cambiar el DNS. Verificar TLS, el comportamiento del WAF y las reglas de la CDN con dos usuarios, comprobando que ninguno pueda recuperar la factura del otro. Mantener bloqueado el origen anterior mientras caducan las cachés DNS.
3. **Volver.** Hacer otro pedido tras el cambio. Repetir la transferencia en sentido inverso a una infraestructura propia nueva. Revocar el acceso a los servicios sustituidos, reiniciar y leer ambos pedidos. Verificar los recibos en un destino que registre los envíos, pausar ante resultados desconocidos y nunca reenviar solo por cambiar de proveedor. Probar las integraciones reales por separado con destinatarios autorizados.
4. **Publicar evidencias.** Repetir en un segundo proveedor de cómputo independiente antes de afirmar que existe portabilidad entre nubes. Registrar combinaciones probadas, volumen de datos, interrupción, escrituras perdidas, tiempo de exportación, costes de transferencia y pasos manuales. Indicar los servicios que aún dependen de la cuenta anterior. Un despliegue correcto por sí solo demuestra únicamente que la carga arranca.

## Adoptar, ampliar o dejar un servicio gestionado

Cada integración admitida debe incluir una guía versionada de migración y un flujo reanudable para servicio local → gestionado, gestionado → local y proveedor → proveedor. Permitir una etapa híbrida o una distribución permanente. Identificar al responsable de las escrituras de cada recurso, las réplicas permitidas, la vigencia de las cachés y el comportamiento ante fallos. Nunca recurrir de forma implícita a secretos obsoletos o a un origen no autorizado.

| Función | Preparación y transferencia | Verificación y reversión |
| --- | --- | --- |
| Secretos | Asignar claves, versiones, políticas de acceso y responsables de rotación. Vincular la identidad de destino, trasladar los valores exportables por un canal protegido y volver a emitir las credenciales no exportables. Probar una instancia piloto antes de cambiar referencias y rotación. | Comprobar lecturas permitidas y denegadas, rotar una vez y verificar recarga o reinicio. Para volver, conciliar las versiones vigentes o emitir credenciales nuevas en el origen antes de redirigir a los clientes. Conservar las claves de recuperación por separado. |
| Registro OCI | Copiar por digest los manifiestos, imágenes de cada plataforma, firmas y certificaciones. Configurar confianza y credenciales de descarga en los nodos. Conservar si se desea una [réplica local](../registries.md). Pausar las publicaciones para la sincronización final y cambiar después el destino de publicación y la configuración de descarga. | Descargar en un nodo limpio de cada arquitectura y verificar firmas. Antes de volver, copiar las publicaciones nuevas al origen, verificar digests y restaurar las rutas anteriores. Una caché por sí sola no recupera los artefactos ausentes. |
| Copias y restauración | Inventariar por separado el estado del clúster, los datos de volúmenes y las copias de aplicaciones. Asignar clases de almacenamiento, claves de cifrado y retención. Mantener la programación anterior mientras se genera un conjunto de recuperación independiente en el nuevo destino. | Restaurar en un clúster vacío y aislado y verificar datos y tiempo de recuperación. Cambiar la programación solo tras el éxito. Conservar las herramientas de lectura y las claves anteriores hasta que expiren las copias. Si las instantáneas no son portables, exportar archivos o datos de aplicación antes de dejar el proveedor. |
| Telemetría, CI/CD y Git | Duplicar la telemetría con un único responsable de notificaciones. Replicar referencias de Git y transferir los metadatos aparte. Validar los flujos sin publicar ni desplegar. | Comparar historial, alertas, referencias y resultados de compilación. Transferir los hooks y permisos de despliegue una sola vez. Para volver, sincronizar los cambios y devolver los permisos antes de habilitar al escritor anterior. |

**Herramientas de migración por desarrollar.** Generar un plan revisable con origen y destino, versiones compatibles, permisos, dependencias, volumen de datos, costes de transferencia, interrupción prevista, pasos manuales y el último punto seguro de reversión. Marcar cada paso como automatizado, manual o bloqueado. Guardar avances y resultados de verificación sin valores secretos. Reintentar las copias interrumpidas de forma segura, exigir la transferencia explícita y separar la limpieza. Informar de cobertura parcial cuando una copia gestionada solo proteja volúmenes o un proveedor exija su propio plano de control. Bloquear la transferencia hasta cubrir las carencias.

**Validación.** Ensayar cada dirección anunciada con una caída del proveedor a mitad de copia, un reinicio, una prueba piloto fallida y una reversión tras una escritura nueva. Verificar el aislamiento de espacios de nombres y la recuperación sin el proveedor anterior. Publicar las combinaciones probadas y los comandos exactos junto con la guía. Exigir estas comprobaciones antes de declarar compatible una ruta de migración.

Empezar con un inventario de solo lectura y una migración de registro. Usar el registro OCI de origen o un archivo verificado para la copia. El [almacén de imágenes de crun](../../../src/kube/agent/crun/image.rs) guarda capas descomprimidas y puede carecer de los blobs originales necesarios para conservar los digests. Guardar digest del plan revisado, identidades de origen y destino, puntos de control, pruebas de validación y fase. Al reanudar comparar el estado del proveedor con el último punto. Exigir revisión ante divergencias. Permitir cancelar antes del cambio. Después aislar al escritor actual y conciliar todos los cambios posteriores antes de volver.

## Sustituir un gestor de flotas

Traspasar la gestión de [máquinas autónomas y miembros de clústeres](16q-fleet.md) sin cambiar sus identidades, su pertenencia a clústeres ni el liderazgo del plano de control.

1. Exportar identidades de flotas, sedes y máquinas, pertenencia actual y deseada, historial de mantenimiento, revisiones de políticas, permisos pendientes, intentos de tareas, puntos de control de traslados y despliegues y referencias de auditoría. Dar al sustituto acceso de solo lectura. Comparar ambas vistas previas de asignación con el mismo inventario y explicar las diferencias antes de continuar.
2. Pausar las acciones nuevas en el ámbito afectado. Conciliar con cada sede y host autónomo los traslados, tareas y operaciones de mantenimiento en curso. Revocar la autoridad del gestor anterior antes de concedérsela al nuevo. Dejar pendientes las sedes y los hosts inaccesibles hasta que confirmen el traspaso y se conozca el estado del trabajo pendiente. Nunca deducir una cancelación por falta de respuesta.
3. Reanudar en una sede con un host autónomo y un miembro de un clúster. Comprobar que ambos rechazan órdenes tardías del gestor anterior, que una tarea en curso termina una sola vez y que un servicio ajeno sigue disponible. Para revertir, repetir el traspaso en sentido inverso con los puntos de control actuales. Mantener sin cambios la orquestación, la entrega y la telemetría de la sede durante todo el proceso.

## Mover cargas entre distribuciones de Kubernetes

1. **Planificar.** Tanto para litek8s → Kubernetes como para Kubernetes → litek8s, inventariar versiones de API, CRD, controladores, StorageClasses, requisitos de ejecución y red, recursos de nube y campos del proveedor. Indicar qué es portable, qué requiere traducción, incompatibilidades, interrupción prevista y límites de reversión. Bloquear la migración si faltan garantías de aislamiento.
2. **Preparar.** Usar manifiestos declarativos e imágenes inmutables. Instalar primero las dependencias y las políticas, asignar identidades y secretos, simular la aplicación en el destino y copiar los datos persistentes con una herramienta compatible. Regenerar identificadores y credenciales propios del clúster. Las transferencias actuales entre WAL y etcd trasladan el estado de litek8s entre sus propios sistemas de almacenamiento. No copiar bases de datos en bruto entre distribuciones.
3. **Transferir.** Validar una instancia piloto, las sumas de los datos restaurados y el acceso del propietario. Detener las escrituras, sincronizar los últimos cambios, transferir una sola vez la responsabilidad de cada controlador y dirigir el tráfico al destino. Mantener el origen aislado para una posible reversión. Si el destino recibió escrituras, conciliarlas antes de volver.
4. **Probar la reversibilidad.** Migrar una aplicación con estado, alerta, Secret, PVC y política de red restringida a un clúster Kubernetes estándar y de vuelta. Probar sustituciones independientes de proveedores, una transferencia fallida y una actualización de versión admitida. Publicar las versiones probadas, el tiempo de interrupción y las conversiones manuales. Conservar las extensiones de cada distribución en capas de configuración separadas.

**Prueba final.** Para cada ruta anunciada, publicar un ejemplo con requisitos, salidas de comandos, punto irreversible, tareas manuales, verificación, reversión y limpieza. Demostrar que el destino reinicia con acceso revocado al origen. Precisar el alcance de cada resultado, incluidos los controladores, lectores de copias y componentes externos necesarios.

## Código y pruebas

[`src/integrations.rs`](../../../src/integrations.rs) · [`src/cli.rs`](../../../src/cli.rs) · [`docs/kubernetes-integrations.md`](../../../docs/kubernetes-integrations.md)
