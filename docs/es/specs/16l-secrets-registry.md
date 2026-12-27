# Especificación 16l · Secretos y registro OCI

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16e](16e-recovery.md), [16k](16k-service-lifecycle.md)

Las [pruebas de servicios](../spec16-qualification.md) cubren la restauración de una instantánea de OpenBao, el desbloqueo tras reiniciar, la identidad de Kubernetes, la rotación y la revocación. Distribution exigió credenciales distintas para cada registro en la copia OCI bidireccional y rechazó el acceso anónimo y una contraseña incorrecta. Faltan la custodia independiente de las partes de la clave y la descarga privada desde un trabajador nuevo.

## Paquetes independientes

| Servicio | Despliegue mínimo útil | Comprobaciones de producción |
| --- | --- | --- |
| Secretos | Secrets nativos cifrados o proveedor externo. Ofrecer [OpenBao](https://openbao.org/docs/auth/kubernetes/) con almacenamiento persistente y autenticación acotada de cargas. Reutilizar el [ejemplo de plataforma](../../../examples/platform/README.md) para pruebas. | Sustituir la clave estática y el acceso amplio de la demostración por custodia independiente de las claves de [desellado](https://openbao.org/docs/concepts/seal/), políticas por espacio de nombres e instantáneas probadas. Para la pasarela, usar archivos o la API del proveedor. Ofrecer [External Secrets](https://external-secrets.io/latest/api/spec/) para otros proveedores y copias deliberadas en Secrets. La [inyección en variables de entorno](https://kubernetes.io/docs/tasks/inject-data-application/distribute-credentials-secure/) exige reiniciar al rotar. Migrar las credenciales internas renovables tras el arranque. |
| Registro OCI | [Distribution](https://distribution.github.io/distribution/about/deploying/) con TLS, autenticación y almacenamiento duradero, o el registro de Gitea si ya está instalado. Reutilizar la [configuración de réplicas del nodo](../registries.md). | Verificar desde cada nodo la descarga autenticada por digest con nombres que el host pueda resolver y una CA de confianza. Probar caché vacía, política de acceso al origen, retención, recolección de basura y restauración. Mantener disponible por separado la imagen del propio registro. |

Distribuir inventarios y comprobaciones independientes. Empezar con un registro inicializado desde el paquete sin red y una carga con un Secret cifrado. Después validar cada proveedor opcional sin exigir el otro paquete. Distinguir la disponibilidad del proveedor del permiso para leer una ruta o imagen concreta. Mostrar solo referencia, versión y caducidad en diagnósticos.

Para credenciales de la pasarela, autorizar solo a esta a leer claves de proveedores. Probar actualización de archivos y reinicios controlados para consumidores de variables de entorno. Mantener credenciales de arranque, sellado y recuperación fuera de las dependencias que desbloquean. Usar el [procedimiento de migración](16r-migration.md) para transferir el servicio y conservar lectores anteriores.

**Prueba final.** En un nodo vacío, descargar una imagen privada y leer un secreto autorizado. Rotar ambas credenciales, reiniciar, rechazar credenciales obsoletas y comprobar que otro espacio no reutilice la autorización. Sellar el almacén y detener el registro por separado. Confirmar que las demás cargas siguen disponibles y que la recuperación no depende del servicio caído.

## Código y pruebas

[`src/registries.rs`](../../../src/registries.rs) · [`src/kube/agent/pull_secrets.rs`](../../../src/kube/agent/pull_secrets.rs) · [`examples/platform/README.md`](../../../examples/platform/README.md)
