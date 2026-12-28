# Especificación 16p · Git, compilaciones y entrega

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16j](16j-agent-runs.md), [16l](16l-secrets-registry.md)

Las [herramientas de promoción](../spec16-qualification.md) verifican el contenido firmado de un push, las pruebas de compilación firmadas por separado y una aprobación de publicación antes de preparar un cambio sobre una entrada exacta de Git. Una prueba en un repositorio desechable revierte la propuesta. Las pruebas sin conexión utilizan eventos sintéticos y claves de prueba locales.

## De un repositorio a producción

- **Repositorios y entrega.** Separar Gitea, registro, ejecutores y litecd del ejemplo de plataforma. Empezar con un servicio Git remoto o Gitea con SQLite para una instancia. Lanzar Jobs de compilación aislados y efímeros desde eventos autenticados. Mantener los permisos de firma y despliegue fuera de compilaciones sin confianza. Promover imágenes por digest inmutable mediante Git y probar la reversión. Medir el coste en reposo de los ejecutores por separado.

Usar una revisión y un identificador de compilación en todas las etapas. Autenticar webhooks, eliminar reintentos duplicados y fijar origen y entradas. Ejecutar cambios sin confianza en el perfil de Job aislado sin socket Docker del host. Separar cachés por repositorio y nivel de confianza. Autorizar a un publicador independiente con escritura limitada tras las comprobaciones. Firmar el digest y registrar el origen y la SBOM.

Crear un espacio de vista previa con plazo, cuota y ruta temporal. Exigir aprobación antes de actualizar el repositorio de entornos. Para los [cambios propuestos por agentes](16u-application-maintenance.md), comprobar de forma independiente la autorización humana o la política aplicable al artefacto y destino exactos. Usar un único controlador de CD para reconciliar preproducción y producción. Permitir elegir por separado alojamiento Git, ejecutor y entrega. Aplicar las comprobaciones de migración a hooks, secretos, referencias, metadatos y transferencia del controlador.

**Prueba final.** Repetir el evento, cancelar una compilación y dejar vencer una vista previa. Verificar limpieza, una publicación por compilación aceptada y ausencia de credenciales de producción en tareas sin confianza. Desplegar el mismo digest desde un servicio Git local y uno alojado en ensayos separados. Revertir el cambio de Git y verificar que la versión anterior sana atienda tráfico.

## Código y pruebas

[`examples/platform/README.md`](../../../examples/platform/README.md) · [`examples/platform/smoke.sh`](../../../examples/platform/smoke.sh) · [`examples/litecd`](../../../examples/litecd)
