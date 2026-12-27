# Especificación 16q · Inventario de nodos, pertenencia a clústeres y mantenimiento

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16f](16f-rolling-upgrades.md), [16h](16h-artifact-trust.md)

La [prueba de traslado](../spec16-qualification.md) lleva un trabajador independiente a A, luego a B, de vuelta a A y por último fuera de ambos clústeres. El origen puede aplazar la baja por un presupuesto de interrupción o advertir de la capacidad reducida. La prueba de cuatro hosts espera un Pod de reemplazo en otro trabajador y comprueba que las credenciales anteriores ya no funcionan. Un gestor externo a ambos clústeres consulta el resultado de cada alta interrumpida.

## Una máquina durante toda su vida útil

Gestionar una máquina tanto cuando funciona por su cuenta como cuando pertenece a un clúster o se traslada entre clústeres. En todos estos casos el operador puede inventariarla, mantenerla y actualizar su sistema operativo. Al salir de un clúster se conservan la inscripción en la flota, el historial de mantenimiento y el acceso de gestión al host.

[Uno o varios gestores de flotas](16t-multiple-fleets.md#dónde-se-ejecutan-los-gestores-de-flotas) pueden ejecutarse fuera de todos los clústeres gestionados. La máquina conserva su identidad en la flota aunque cambie el líder de Kubernetes o el gestor de flotas.

**Hoy.** Los [archivos de clúster](../clusters.md) permiten instalar y retirar nodos de trabajo. El líder puede evaluar solicitudes de incorporación, salida o mantenimiento de un worker. El cliente externo muestra un traslado a partir de un inventario con fecha. El [mantenimiento gradual](../clusters.md#mantenimiento-gradual) aún requiere un Node gestionado. Las actualizaciones autónomas y los traslados reanudables siguen siendo propuestas.

## Primero el inventario

Empezar con un [inventario de solo lectura](16t-multiple-fleets.md) fuera del servidor y del agente de nodo de litek8s. Asignar a cada máquina inscrita un identificador estable y una credencial de gestión revocable independientes de cualquier clúster. Conservar la ficha en el gestor de flotas o de máquinas para que sobreviva a la eliminación del Node de Kubernetes. Los nombres de host y de Node y las direcciones pueden reutilizarse.

| Inventario | Información para el operador |
| --- | --- |
| Máquina | Identificador, responsable, sede, arquitectura, CPU, memoria, almacenamiento, dispositivos y conectividad |
| Software | Sistema operativo y kernel actuales y deseados, identificador de arranque, versiones del runtime y de litek8s si están instalados, actualizaciones disponibles y reinicio pendiente |
| Pertenencia | Clúster deseado y clúster actual verificado, función y UID del Node en ese clúster, o estado autónomo confirmado. Mostrar aparte el avance y los impedimentos del traslado. |
| Mantenimiento | Salud, último contacto, origen y antigüedad del informe, ventana de mantenimiento, tareas pendientes, último resultado e historial |

Un host autónomo puede funcionar sin Kubernetes. Una máquina con su propio clúster de un nodo también figura en el inventario. Aplicar a ese clúster las medidas de protección correspondientes, incluida la planificación de interrupciones y recuperación. Si se pierde el contacto, conservar la última pertenencia confirmada y marcarla como obsoleta. La desconexión nunca habilita la reasignación de la máquina.

## Cómo responde el clúster

El gestor de flotas pide al clúster que incorpore una máquina, libere a un miembro o lo prepare para mantenimiento. El clúster decide si puede proceder. Enviar la solicitud al líder actual del plano de control mediante la API del clúster. Incluir el identificador de operación, la generación del plan, los identificadores del clúster y de la máquina, la función solicitada y, para un miembro actual, el UID esperado del Node. Vincular cada respuesta a su solicitud y al paso actual.

| Respuesta del clúster | Ejemplo | Acción del gestor de flotas |
| --- | --- | --- |
| Aceptar | Se permite la función de nodo de trabajo solicitada. | Iniciar el paso autorizado y seguir su progreso. Esperar la confirmación de que ha terminado. |
| Advertir | Al retirar este nodo quedará un solo nodo de trabajo apto. | Mostrar el impacto. Resolver la advertencia mediante una política o la confirmación del operador para este plan. Esperar a que el clúster acepte el paso. |
| Aplazar | Un presupuesto de interrupción protege la última réplica disponible. | Pausar y mostrar qué debe cambiar. Volver a consultar cuando otra réplica esté disponible. |
| Rechazar | El clúster prohíbe esta función o ha cambiado el UID del Node. | Detener la operación y exigir una solicitud corregida. El operador no puede anular un rechazo al reconocer una advertencia. |

Devolver un código de motivo, los recursos afectados y una explicación de cómo proceder con cada advertencia o bloqueo. Revisar las condiciones antes de actuar e informar de los cambios durante la operación. Si un desalojo falla tras la aprobación, informar del bloqueo del drenaje y mantener el host en el clúster. Un tiempo de espera agotado, una respuesta obsoleta o una desconexión nunca autorizan a continuar.

## Incorporación, salida y traslado

Admitir los recorridos de máquina autónoma a clúster, de clúster a máquina autónoma y de clúster A a clúster B, incluido el regreso a A. Permitir que el operador elija cualquier clúster autorizado y compatible mediante su adaptador. Empezar con nodos de trabajo en dos clústeres litek8s independientes. Validar por separado otras distribuciones de Kubernetes y las funciones del plano de control. Mostrar las combinaciones incompatibles antes de modificar el origen o el destino.

1. **Vista previa.** Vincular el plan a la pertenencia observada y a las identidades de la máquina y de todos los clústeres afectados. Pedir a cada clúster afectado que evalúe su parte sin modificar el estado. Para un traslado, comprobar que B admitiría la máquina antes de que A empiece a drenarla. Comprobar permisos, compatibilidad, capacidad, dependencias de datos y el último punto seguro de reversión. Evitar que coincidan traslados, actualizaciones del sistema y mantenimiento en la misma máquina.
2. **Salir si pertenece a un clúster.** Solicitar la retirada al clúster de origen. Este impide nuevas asignaciones, respeta los presupuestos de interrupción y verifica los reemplazos mediante el [procedimiento de drenaje](16f-rolling-upgrades.md). Esperar a que confirme que es seguro retirar el nodo. Resolver la situación de las cargas locales, los volúmenes y los procesos de escritura antes de liberar el nodo. Trasladar el nodo no migra aplicaciones ni borra discos. Planificar aparte la [migración de datos y cargas](16r-migration.md). Retirar un miembro del plano de control exige además un traspaso seguro, una copia de seguridad y comprobaciones de cuórum.
3. **Confirmar la liberación.** Detener el agente de origen, revocar su acceso al clúster y verificar la retirada del registro del Node, las rutas, los montajes y el estado activo de las cargas. Aislar de la siguiente instalación los datos y credenciales de origen conservados. Mantener el acceso de la flota y los servicios independientes del host. El host y el clúster de origen deben confirmar que el origen ya no puede asignar cargas antes de que el gestor registre la liberación. Terminar aquí si la máquina debe quedar autónoma.
4. **Incorporar si se solicita.** Pedir al destino que vuelva a comprobar la admisión y autorice la inscripción. Usar credenciales nuevas y de alcance limitado. El destino verifica el nuevo UID del Node, la función, el runtime, la red, las políticas y la disponibilidad antes de admitir cargas. Registrar la pertenencia cuando el destino la confirme. Nunca copiar credenciales de clúster ni reutilizar una identidad de Node anterior.
5. **Recuperar.** Guardar cada paso verificado fuera de ambos clústeres. Tras una interrupción, consultar la operación por su identificador y comprobar el host y la pertenencia en ambos lados antes de reintentar. Repetir la misma solicitud debe reanudar la operación o devolver su resultado sin repetir los pasos completados. Si la inscripción falla después de la liberación, mantener la máquina gestionada y sin aceptar cargas hasta resolver la incorporación parcial. Para regresar al origen, autorizar una inscripción nueva. Impedir que dos clústeres controlen el mismo nodo de trabajo.

## Actualizaciones del sistema y mantenimiento de nodos

Usar un gestor de máquinas existente o un cliente opcional para descargar planes firmados con caducidad y aplicarlos durante ventanas de mantenimiento. Empezar con hosts Linux con systemd y un actualizador del sistema. Registrar por separado los parches y las actualizaciones del sistema operativo, reinicios, reparaciones y actualizaciones de litek8s. Permitir mantener la máquina fuera de servicio hasta que el operador la habilite. El acceso al inventario no concede permisos de consola, reinicio ni inscripción.

- **Máquina autónoma.** Comprobar servicios locales, datos y opciones de recuperación. Ejecutar el trabajo aprobado sin depender de una API de clúster ni instalar Kubernetes temporalmente. Verificar la versión instalada, el identificador de arranque tras un reinicio, la salud de los servicios y el restablecimiento del contacto con la flota.
- **Miembro de un clúster.** Solicitar el mantenimiento al clúster actual y esperar su autorización antes de una intervención que interrumpa el servicio. Este controla el bloqueo de nuevas asignaciones, el desalojo, la capacidad y la disponibilidad. El gestor de máquinas controla los cambios del sistema operativo y el reinicio. Verificar la salud del host y la disponibilidad del clúster antes de restablecer el estado de planificación anterior. Conservar la pertenencia durante el mantenimiento ordinario.

Asignar un único responsable de mantenimiento por máquina. Limitar cada permiso a esa máquina, la operación aprobada y su ventana de mantenimiento. Bloquear las actualizaciones desatendidas si el gestor de máquinas no puede garantizar un único responsable o respetar un drenaje obligatorio. Conservar la mayor generación aceptada y el resultado. Rechazar planes caducados, repetidos o incompatibles entre sí. Si se pierde la respuesta del actualizador, comprobar la versión instalada y el identificador de arranque antes de reintentar.

Usar [grupos piloto y controles de parada](16t-multiple-fleets.md) para actualizaciones a mayor escala. Mantener opcional el acceso interactivo mediante herramientas como MeshCentral.

## Comportamiento durante una partición

| Carga | Decisión local | Antes de reanudar |
| --- | --- | --- |
| Servicio local existente | Continuar donde la política permita usar dependencias verificadas en caché. | Conciliar la revisión deseada y retirar rutas obsoletas. |
| Agente con autoridad delegada | Limitar la ejecución al plazo y concesión restantes. Denegar acciones privilegiadas nuevas sin autorización vigente. | Validar identidad, titularidad del intento, presupuesto y punto de control. |
| Escritor exclusivo | Detener escrituras al vencer la concesión de almacenamiento. Bloquear el reemplazo hasta aislar al escritor anterior. | Comprobar la exclusividad con el sistema de almacenamiento. |

Limitar las colas en disco durante la desconexión. Al recuperar el contacto, conciliar el estado actual y descartar las órdenes obsoletas. Mantener el arranque, la planificación y la recuperación locales independientes del servicio de flota. En sedes que necesiten planificación autónoma durante cortes prolongados, preferir clústeres independientes para que el cuórum no dependa del enlace entre sedes.

Una instalación autónoma de litek8s funciona sin base de datos de flota, sondeos ni cliente de flota residente.

## Pruebas de aceptación

- Inventariar un host sin Kubernetes, actualizar su sistema operativo y reiniciarlo. Incorporarlo a A, realizar mantenimiento sin retirarlo, trasladarlo a B, dejarlo autónomo y reincorporarlo a A. Comprobar que se conservan una única ficha de inventario y el historial, se emiten identidades de Node nuevas y se rechazan las credenciales anteriores.
- Hacer que B rechace la función solicitada. Comprobar que A sigue asignando cargas al nodo. Después, hacer que B acepte la vista previa y que A advierta de la reducción de capacidad. Confirmar la advertencia y bloquear un desalojo durante el drenaje. Verificar que el gestor muestra cada motivo y espera la autorización de A antes de retirar el nodo.
- Bloquear un traslado ante un desalojo denegado, un proceso de escritura local o un origen inaccesible. Interrumpir tras liberar la máquina y durante la inscripción. Reanudar sin doble pertenencia, pérdida de datos ni asignaciones imprevistas.
- Ejecutar un plan de mantenimiento por separado con el cliente de referencia y un gestor de máquinas existente. Perder la respuesta de un reinicio, reiniciar el gestor, desconectar la sede piloto, dejar caducar un permiso y cambiar el plan. Verificar un único reinicio, consumo de disco acotado, ausencia de escritores simultáneos, pausa de la siguiente tanda y recuperación local sin conexión.

## Código y pruebas

[Ciclo de vida del clúster](../../../src/cluster.rs) · [Mantenimiento](../../../src/cluster/upgrade.rs) · [Instalación remota](../../../src/remote.rs) · [Inscripción](../../../src/kube/join.rs) · [Ciclo de vida del nodo](../../../src/kube/controllers/node_lifecycle.rs) · [Prueba del clúster](../../../bench/cluster-e2e.sh)
