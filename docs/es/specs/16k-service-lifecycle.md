# Especificación 16k · Servicios opcionales e instalación sin red

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16d](16d-release-compatibility.md), [16h](16h-artifact-trust.md)

La [herramienta de paquetes sin conexión](../spec16-qualification.md) ordena las dependencias locales, respeta la titularidad de servicios externos y prepara una distribución OCI verificada.

En la [prueba ARM64](../spec16-arm64.md) un trabajador nuevo rechaza la descarga anónima. El mismo digest se descarga por TLS con la CA privada y un Secret del Pod. Se verificó Distribution 3.1.5. Falta otro proveedor para demostrar la interoperabilidad.

## Comprobaciones de interoperabilidad

Publicar para cada integración una descripción breve y versionada junto con un ejemplo funcional. Incluir lo siguiente.

- Identificar productor, consumidor, protocolo público o formato de exportación, operaciones mínimas y extensiones opcionales. Separar el comportamiento exigido de la configuración de cada proveedor.
- Indicar quién puede leer y escribir cada recurso, cuándo caducan las credenciales y qué componente aplica la política. Especificar cómo detectar resultados obsoletos, reintentar una solicitud y recuperarse de la pérdida de cualquiera de las partes.
- Proporcionar entradas de ejemplo y resultados esperados que otra implementación pueda probar sin acceder a datos privados. Bloquear los cambios si falta una garantía de seguridad. Informar por separado de las funciones opcionales ausentes.
- Probar el mismo consumidor con dos implementaciones independientes cambiando solo la configuración de conexión o el adaptador. Probar diferencias de versiones, acceso denegado y una caída. Verificar que se puede retirar la implementación anterior y reiniciar la nueva de forma independiente. Publicar las combinaciones probadas y sus límites.

Un proveedor probado es un punto de partida útil. Marcar la intercambiabilidad como pendiente hasta validar el segundo. Usar la [guía de migración](16r-migration.md) para transferencias con estado.

## Un servicio a la vez

Distribuir manifiestos con versiones fijadas, estimaciones de consumo, comprobaciones de estado y procedimientos de recuperación. Ampliar el [estado de las integraciones](../kubernetes-integrations.md) para mostrar responsable activo, versión, dependencias y salud de cada función. Permitir elegir de forma independiente entre servicio local, externo, híbrido y, cuando sea opcional, desactivado. El modo externo debe funcionar desde el primer arranque sin instalar el servicio local. Mostrar las diferencias y validar requisitos antes de transferir la responsabilidad. Nunca borrar recursos de gestión externa al desinstalar.

| Función | Opción ligera inicial | Qué debe conservarse al sustituirla |
| --- | --- | --- |
| Secretos | Secrets cifrados de Kubernetes y OpenBao opcional | Identidad de carga, referencias a secretos, entrega por archivos o entorno y rotación. Verificar el acceso a los datos cifrados anteriores antes de retirar claves. |
| Imágenes | Distribution o el registro de un servicio Git existente | Digests OCI, firmas, credenciales de descarga y confianza. Verificar una descarga sin caché en cada nodo. |
| Base de datos | PostgreSQL local o una base gestionada compatible | Esquema, transacciones, extensiones, permisos y restauración lógica probada fuera del proveedor de origen. |
| Almacenamiento de objetos | Servicio propio compatible con S3 o un bucket gestionado | Probar las operaciones que usa la aplicación, incluidos controles de acceso, sumas de verificación, metadatos necesarios y retención. |
| Acceso público | Service privado o [entrada](16o-cloud-ingress.md) con DNS externo, WAF y CDN opcionales | Control del dominio, certificados, restricciones de origen, comportamiento de la caché y reglas de filtrado necesarias. Mantener el origen privado hasta superar las comprobaciones. |
| Correo y SMS | Servicio local que registra los envíos en desarrollo, SMTP o adaptador de mensajería para entregas reales | Remitentes autorizados, bajas, estado de entrega y prevención de duplicados. Exigir una elección explícita para activar envíos reales. |
| Recuperación | Exportación local bajo demanda y almacenamiento fuera del nodo | Inventario versionado, operaciones de aplicación, correspondencia de volúmenes, sumas de verificación y prueba de restauración. Permitir que otras herramientas de copia y proveedores de almacenamiento realicen estos pasos. |
| Observabilidad | Registros, métricas y alertas integrados y [comprobaciones de despliegue](16m-app-observability.md) opcionales | Conservar los resultados por ámbito autorizado, el acceso a registros, las métricas de recursos y el escalado automático al cambiar de proveedor. Delegar la ingesta OTLP, las trazas y el almacenamiento prolongado a servicios externos. |
| CI y CD | Jobs efímeros y [litecd](../litecd.md) | Revisión de Git, eventos de compilación, digest y estado de despliegue. Validar diferencias de flujos y controladores antes de transferir la escritura. |
| Servicio Git | Gitea con SQLite | Referencias de Git, hooks y permisos. Inventariar incidencias, solicitudes de cambio, archivos grandes y otros metadatos que requieran migración aparte. |

Permitir que un clúster autogestionado use servicios de nube independientemente del proveedor de nodos o del CCM. Por ejemplo, conservar el registro local como caché, usar un gestor de secretos administrado y enviar copias cifradas a un segundo proveedor. Mantener estables los manifiestos de las cargas mediante configuración específica de cada entorno. Preferir integraciones estándar de Kubernetes y adaptadores opcionales de proveedor. Cargar solo los que se utilicen. Limitar las credenciales temporales a la operación y al espacio de nombres cuando sea posible, separando descargas de nodos, lecturas de aplicaciones y escrituras de copias.

Empezar con una CLI que genere manifiestos estándar o un chart fijado y muestre sus diferencias. Registrar responsable y versión de cada objeto gestionado. Permitir planificar, validar, instalar o adoptar, comprobar salud, actualizar, exportar y retirar por separado. Exigir adopción explícita de objetos existentes. Conservar recursos externos y datos retenidos. Delegar la reconciliación continua en los controladores existentes. Evitar un runtime nuevo de complementos.

## Distribución sin conexión

**Arranque.** Precargar imágenes verificadas de los servicios necesarios en los nodos aptos o usar una réplica independiente del registro. Mantener disponibles la identidad del clúster y las claves de descifrado y recuperación con independencia de los Pods que las necesiten. Iniciar almacenamiento, API y red primero. Desplegar dependencias cuando estén listas, rechazar ciclos y bloquear solo a los consumidores. Probar el arranque en frío sin internet y repetir con el gestor de secretos sellado y el registro inaccesible. Los demás Pods y el acceso de recuperación deben seguir funcionando.

Crear un inventario por arquitectura de binarios, imágenes OCI, recursos de VM, charts, manifiestos, firmas, SBOM, plantillas de configuración y herramientas de migración. Importar en un host vacío sin credenciales en el paquete. Distinguir dependencias de arranque de las necesarias para una función. Mostrar estimaciones de disco y memoria antes de instalar.

**Prueba final.** Reaplicar un plan intacto sin escrituras. Interrumpir y reintentar la instalación, rechazar archivos ausentes antes de modificar, restaurar la última revisión sana tras una actualización fallida y retirar un servicio sin tocar los datos adoptados. Ejecutar la misma carga con un servicio local, remoto e híbrido.

## Código y pruebas

[`src/integrations.rs`](../../../src/integrations.rs) · [`src/cluster.rs`](../../../src/cluster.rs) · [`src/install.rs`](../../../src/install.rs)
