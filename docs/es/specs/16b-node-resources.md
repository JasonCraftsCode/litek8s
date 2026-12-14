# Especificación 16b · Capacidad y presión de los nodos

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16a](16a-capacity-benchmarks.md)

## Empezar con solicitudes precisas

El nodo actual ofrece toda la capacidad como asignable, anuncia 100 GiB fijos de almacenamiento temporal e inicia tres condiciones de presión en falso. El planificador incluye contenedores de inicio reiniciables y sobrecarga del Pod. El cálculo de cuotas toma el mayor valor entre la suma de aplicaciones y el mayor contenedor de inicio. Unificar las solicitudes efectivas conservando las diferencias entre solicitudes, límites y recursos aún ocupados durante el cambio de tamaño.

1. Añadir casos comunes de admisión, cuota y planificación. Una aplicación de 64 MiB con un auxiliar reiniciable de 16 MiB y 8 MiB de sobrecarga solicita 88 MiB. Un contenedor de inicio posterior de 96 MiB que coincida con el auxiliar eleva el pico a 120 MiB. Probar Pods nuevos y residentes, desalojo por prioridad, liberación de cuota y asignación directa.
2. Detectar límites del host y cgroups y los sistemas de archivos de imágenes, registros y volúmenes temporales. Evitar contar un disco compartido dos veces. Descontar una vez las reservas del sistema, orquestador y desalojo. Usar las solicitudes reales de almacenamiento efímero en la asignación. Marcar las medidas ausentes como desconocidas. Mostrar reservas y recursos disponibles en el diagnóstico.
3. Medir memoria, bytes, inodos y PID. Publicar transiciones de presión con umbrales de recuperación y periodo de estabilización. Recuperar primero imágenes sin uso y registros vencidos, luego desalojar por prioridad y uso relativo a lo solicitado. Distinguir este desalojo del mantenimiento voluntario. Validar límites de espacio temporal, PID y E/S por runtime y rechazar perfiles que exijan controles incompatibles.

**Prueba final.** Provocar cada condición en un nodo pequeño desechable. Verificar que cese la asignación de las cargas afectadas, que respondan la API y los latidos y que la asignación se reanude sin oscilaciones. Drenar el nodo para restaurar las reservas anteriores si el cambio deja margen insuficiente.

## Código y pruebas

[`src/kube/agent/mod.rs`](../../../src/kube/agent/mod.rs) · [`src/kube/controllers/scheduler.rs`](../../../src/kube/controllers/scheduler.rs) · [`src/kube/quota.rs`](../../../src/kube/quota.rs) · [`src/kube/resize.rs`](../../../src/kube/resize.rs)
