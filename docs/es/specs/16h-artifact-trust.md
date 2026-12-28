# Especificación 16h · Confianza en artefactos e imágenes

**Implementación opcional** · Consulta la [política de host](../install.md#fijar-una-política-de-host-sin-conexión)
y los [permisos de imagen](../registries.md#autorizar-imágenes-de-pods).
La caché sigue compartida por defecto. La [prueba en Linux ARM64](../spec16-qualification.md) denegó el uso de la caché desde otro namespace, tras revocar el permiso y tras recrear el namespace. Falta comprobar los runtimes externos.

[Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16c](16c-namespace-isolation.md), [16d](16d-release-compatibility.md)

## Dos comprobaciones independientes

Ampliar la [verificación de versiones](../install.md) al ejecutable, núcleo invitado, imagen raíz, auxiliares, paquetes sin red y actualizaciones exactos de cada host. Registrar digest, plataforma, firmante, procedencia y referencia a la SBOM. Verificar una política de confianza fijada antes de preparar y de activar. Admitir raíces de confianza sin red, rotación y revocación. Integrar analizadores externos opcionales y vincular sus resultados al digest.

La [caché actual](../limitations.md) se comparte en el nodo. Separar el permiso de uso de la verificación del contenido. Resolver etiquetas a digests inmutables y comprobar permisos también al reutilizar caché, montar imágenes e iniciar contenedores de inicio o depuración. Limitar permisos por clúster, UID del espacio de nombres, identidad, repositorio, digest, revisión de política y caducidad. Excluir credenciales de los registros. Admitir imágenes precargadas con autorización explícita en instalaciones desconectadas.

**Prueba final.** Llenar la caché desde un espacio de nombres y demostrar que otro no inicia la misma imagen privada sin permiso propio. Probar revocación, recreación del espacio, cambio de etiquetas, caducidad sin red y paquete alterado. Conservar la versión verificada en ejecución ante fallos de activación. Nunca volver a un artefacto sin confianza.

## Código y pruebas

[`install.sh`](../../../install.sh) · [`src/registries.rs`](../../../src/registries.rs) · [`src/kube/agent/pod.rs`](../../../src/kube/agent/pod.rs) · [`src/kube/agent/crun/image.rs`](../../../src/kube/agent/crun/image.rs)
