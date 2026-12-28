# Especificación 16g · Ciclo de vida de los monitores OCI

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16a](16a-capacity-benchmarks.md), [16d](16d-release-compatibility.md)

## Conservar el ciclo de vida actual

**Separar la supervisión.** El [instalador](../../../src/install.rs) reemplaza atómicamente el ejecutable. Los [monitores actuales](../../../src/kube/agent/crun/shim.rs) mantienen el inodo anterior en uso. Empaquetar primero el monitor y el auxiliar de pausa para PID compartidos por separado con un formato de estado versionado. Conservar el binario único por defecto. Comparar [conmon](https://github.com/containers/conmon) por contenedor y [conmon-rs](https://github.com/containers/conmon-rs) por Pod. Probar Pods de uno y varios contenedores, bytes retenidos tras actualizar, PSS en reposo, conexión interactiva, rotación de registros, salida y falta de memoria, limpieza de montajes y pérdida del monitor. Registrar el monitor de cada entorno. Adoptar monitores anteriores hasta que terminen sus cargas. Actualizar el propio monitor en ejecución puede requerir drenar el nodo.

Definir un contrato pequeño de arranque y adopción sobre el runtime actual. Guardar tipo de monitor, versión del estado, identidad del proceso e intento de contenedor antes de anunciar éxito. Asignar un único responsable de salidas y limpieza. Comparar el auxiliar independiente con el predeterminado antes de adoptar dependencias externas. Elegir un backend adicional solo si mejora espacio retenido o memoria sin perder funciones necesarias.

**Prueba final.** Actualizar dos veces durante un Pod prolongado de varios contenedores. Comprobar identidades estables, registros actuales y anteriores, cambio de tamaño de TTY, recogida de procesos con PID compartido, códigos de salida y limpieza al detener el monitor. Revertir la selección para nuevos inicios y seguir adoptando auxiliares existentes. Rechazar registros desconocidos sin duplicar contenedores.

## Código y pruebas

[`src/kube/agent/crun/mod.rs`](../../../src/kube/agent/crun/mod.rs) · [`src/kube/agent/crun/shim.rs`](../../../src/kube/agent/crun/shim.rs) · [`src/install.rs`](../../../src/install.rs)

## Implementación y validación

El [monitor independiente](../runtime-integrations.md#monitor-independiente-de-crun)
distribuido es la única opción y se usa por defecto. Su contrato v1 cubre
los Pods de crun del host y de los invitados. Docker mantiene su propio ciclo
de reinicio. Una compilación anterior con el monitor integrado sirve como
referencia. Ningún monitor externo ha superado la validación.

En una [VM pequeña](../../../CONTRIBUTING.md#small-host-fixture) recién creada
con crun, iproute2, iptables, kubectl y Python 3.10 o posterior, ejecute la
[prueba de ciclo de vida](../../../bench/node/oci_monitors.py) como root.
Cada argumento indica un directorio de versión con un agente v1 y su
auxiliar correspondiente. Use una VM desechable con el runtime vacío y sin
variables de entorno de clientes. Destrúyala al terminar, incluso si falla.

```sh
python3 bench/node/oci_monitors.py lifecycle --disposable-vm /opt/a/bin /opt/b/bin /opt/c/bin > trial.jsonl
```

Exija el registro final `passed`. La prueba inicia un contenedor y luego
dos con un espacio de PID compartido. Reemplaza ambos ejecutables dos veces
y vuelve a A. Comprueba la adopción, la rotación y los registros anteriores,
la entrada y el tamaño del TTY, la recogida de huérfanos, la salida 37, OOM
y la pérdida forzada del monitor. Las dieciséis muestras por etapa, una por
segundo, incluyen PSS, ciclos acumulados de CPU, memoria del cgroup y memoria
disponible del invitado. Los bytes de ejecutables eliminados se cuentan una
sola vez por dispositivo e inodo en cada muestra.

Para comparar monitores externos, use `sample KIND SHAPE STAGE PID...` con
la misma carga y secuencia de reemplazos. Indique `single` o `multi` y
todos los PID de los monitores, incluido el auxiliar del espacio de PID.
Use `bundled` para el binario anterior, `standalone` para este par, `conmon`
por contenedor y `conmon-rs` por Pod. El muestreo por sí solo no valida un
backend. La [prueba ARM64](../spec16-core.md) cubre tres versiones del servidor con el monitor independiente y la vuelta a la primera. Quedan pendientes las comparaciones con monitores externos.
