# Especificación 16s · Validación por plataforma

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16d](16d-release-compatibility.md)

Consulta los [resultados en Windows y FreeBSD](../platforms.md) de la versión de Linux probada en Fedora.

## Compatibilidad por función

Conservar [Linux en producción y Apple silicon en desarrollo](../platforms.md). Priorizar el binario de Linux en WSL 2 sobre Windows y probar FreeBSD por separado. Evaluar por separado el cliente, el plano de control y el nodo de trabajo. Los [nodos Windows](https://kubernetes.io/docs/concepts/windows/intro/) nativos necesitan imágenes, runtime y semántica de red de Windows. Investigar por separado las cargas nativas de BSD y macOS.

1. Separar las operaciones remotas portables de los lanzadores de cada host. Probar instalación, TLS, kubeconfig, selección de contexto, reenvío de puertos, registros y MCP de solo lectura con un clúster Linux remoto aislado. Conservar la protección que limita MCP a destinos litek8s.
2. Validar un invitado Linux local por host y arquitectura. Comprobar archivos compartidos, conectividad, reinicio, consumo y desinstalación. Anunciar virtualización anidada solo tras una prueba real de aislamiento. Ofrecer la selección explícita de un nodo KVM remoto si falta compatibilidad local.
3. Aplazar la decisión de nodos nativos por sistema operativo. Reutilizar la interfaz de runtime de Pods. Exigir etiquetas veraces del sistema, imágenes compatibles y pruebas de aislamiento, volúmenes y red antes de aceptar cargas.

## Invitados Windows y FreeBSD en Fedora

Usar invitados desechables separados y un directorio `LITEK8S_HOME` nuevo para cada prueba. Registrar el origen de la imagen, la compilación del sistema operativo, la arquitectura y la versión o el resumen criptográfico de litek8s. Comprobar el contexto de kubeconfig y el socket de Docker antes de usar clientes.

- **Windows.** Verificar WSL 2 con `wsl.exe --list --verbose` y registrar el kernel de Linux desde la distribución. Ejecutar allí el binario de Linux. Comprobar por separado la CLI, la disponibilidad de la API y del Node, la ejecución de un Pod y sus registros. Distinguir un fallo de virtualización anidada de un fallo de litek8s. Identificar expresamente los resultados de WSL 1.
- **FreeBSD.** Indicar si el binario se ejecuta de forma nativa, mediante la [compatibilidad binaria con Linux](https://docs.freebsd.org/en/books/handbook/linuxemu/) o en una VM Linux. Probar primero la CLI. Registrar por separado los resultados de la API y de las cargas en cada entorno.

**Prueba final.** Publicar por función resultados aprobados, bloqueados y sin probar. Detener las acciones incompatibles antes de modificar el host. Verificar que revertir el lanzador conserve clústeres, contextos y volúmenes existentes.

## Código y pruebas

[`src/dev/vm.rs`](../../../src/dev/vm.rs) · [`src/dev/guest.rs`](../../../src/dev/guest.rs) · [`src/kube/agent/runtime.rs`](../../../src/kube/agent/runtime.rs) · [`tests/mcp.rs`](../../../tests/mcp.rs)
