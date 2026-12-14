# Especificación 16s · Validación por plataforma

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16d](16d-release-compatibility.md)

## Compatibilidad por función

- **Plataformas.** Conservar [Linux en producción y Apple silicon en desarrollo](../platforms.md). Validar primero CLI y MCP remotos en Windows, Mac Intel y FreeBSD, después invitados Linux mediante WSL2 o una VM donde sea posible. Evaluar por separado instalación, red, almacenamiento y virtualización. Los [nodos Windows](https://kubernetes.io/docs/concepts/windows/intro/) nativos necesitan imágenes, runtime y semántica de red de Windows. Investigar por separado las cargas nativas de BSD y macOS.

1. Separar las operaciones remotas portables de los lanzadores de cada host. Probar instalación, TLS, kubeconfig, selección de contexto, reenvío de puertos, registros y MCP de solo lectura con un clúster Linux remoto aislado. Conservar la protección que limita MCP a destinos litek8s.
2. Validar un invitado Linux local por host y arquitectura. Comprobar archivos compartidos, conectividad, reinicio, consumo y desinstalación. Anunciar virtualización anidada solo tras una prueba real de aislamiento. Ofrecer la selección explícita de un nodo KVM remoto si falta compatibilidad local.
3. Aplazar la decisión de nodos nativos por sistema operativo. Reutilizar la interfaz de runtime de Pods. Exigir etiquetas veraces del sistema, imágenes compatibles y pruebas de aislamiento, volúmenes y red antes de aceptar cargas.

**Prueba final.** Publicar por función resultados aprobados, bloqueados y sin probar. Detener las acciones incompatibles antes de modificar el host. Verificar que revertir el lanzador conserve clústeres, contextos y volúmenes existentes.

## Código y pruebas

[`src/dev/vm.rs`](../../../src/dev/vm.rs) · [`src/dev/guest.rs`](../../../src/dev/guest.rs) · [`src/kube/agent/runtime.rs`](../../../src/kube/agent/runtime.rs) · [`tests/mcp.rs`](../../../tests/mcp.rs)
