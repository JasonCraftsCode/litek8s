# Compatibilidad entre versiones

El par candidato es 0.2.28 (commit de origen `c6e4b89d`) y la rama de
desarrollo 0.2.29. Esta incluye cambios posteriores a la etiqueta 0.2.29.
Compare los hashes del commit y de los artefactos además de las versiones.
La prueba cubre el WAL en claro de `tests/fixtures/compatibility/0.2.28.wal`.
Es un registro de Secret sin modificar escrito por la API HTTPS de una
compilación de esa versión. Su secuencia es 42, su revisión 56 y el UID
empieza por 970a51bc. Ejecute
`bench/release-compatibility/run.sh` desde el repositorio para compilar la
versión fijada y probarla con esta rama. Usa directorios temporales y TLS
local. Comprueba la incorporación y el latido de un cliente anterior, una
escritura con tres votantes mixtos y lecturas en seguidores, la reversión
previa al cifrado y la restauración separada del contenido y el UID del Secret.
Ejecute `dev/cargo test --lib compatibility::tests` para probar la recuperación
tras una interrupción y el rechazo de la reversión posterior a la activación.
Los saltos de versión, los clústeres mixtos en producción y la reversión
completa de aplicaciones siguen sin verificar.
No hay compromiso de soporte para producción.

## Comprobar un servidor detenido

```sh
litek8s server compatibility --data-dir "$DATA" --target 0.2.29
litek8s server compatibility --data-dir "$DATA" --target 0.2.28
```

La comprobación lee el registro local y verifica la reproducción del WAL
en claro para el destino anterior. No verifica las funciones en uso, las
API retiradas ni el binario instalado. La ausencia de registro indica datos
heredados. El arranque comprueba el lector antes de abrir los datos. La
reescritura del WAL guarda el estado de preparación después de leerlo y antes
de compactarlo. Activa el resultado tras el reemplazo atómico y la
sincronización del directorio. Reinicie con el mismo modo y las mismas claves
para continuar. Conserve fuera del nodo el directorio completo detenido, PKI,
claves, configuración, exportaciones de volúmenes y ejecutable anterior.

**Último paso reversible** para este par es la copia verificada del WAL en
claro antes de habilitar otra política, activar alta disponibilidad, cambiar
de almacenamiento o usar una API o función de nodo nueva. Después restaure
la copia anterior en un equipo aislado. El binario original desconoce el
nuevo marcador. Nunca lo ejecute sobre datos activos o a medio convertir.
No degrade directamente un votante o aprendiz registrado.

## Inventario de formatos

La generación 1 es el formato común. Cada componente conserva su versión.

| Componente | Lectura y escritura | Transición y límite de reversión |
| --- | --- | --- |
| API Kubernetes y CRD | Versiones anunciadas y versiones servidas y almacenadas de cada CRD | Mantenga las antiguas hasta migrar clientes y objetos. Revierta antes de retirar un lector. |
| Trabajador | Agente v1 y extensiones Hello | La incorporación comprueba ambos lectores. Sin anuncio se usa la base heredada. Use solo extensiones anunciadas y drene antes de retirarlas. |
| Monitor OCI | PID heredado o independiente v1, registros nuevos v1 | Adopte al propietario registrado y drene antes de retirar el lector. |
| Recursos de VM | Manifiesto, estado y control del VMM v1. Protocolo del invitado v2, versión exacta del invitado | Antes de actualizar o revertir, drene con la versión original y espere a que salgan los invitados compartidos inactivos. Sustituya el conjunto completo. Si quedan VM v1 activas, restaure el paquete v1 para drenarlas. |
| WAL | Líneas JSON en ambas versiones y AES-GCM v1 en desarrollo | Reproduzca y reescriba con la nueva política. Detenga la reversión antes de la primera escritura cifrada. |
| Entradas y capturas Raft | Entradas antiguas, protecciones 0–2 y de eventos 1, capturas con recuento en desarrollo | Cada votante y aprendiz debe anunciar las protecciones necesarias. Conserve la captura y los lectores previos. |
| etcd | JSON actual y AES-GCM v1 opcional | Use una exportación verificada sin conexión y un prefijo nuevo. Sin reversión directa. |
| CSI | Diarios de nodo actuales y registro de controladores CSI 1.x | Termine la desconexión y recuperación con el controlador original antes de cambiar de lector. |
| Claves | Lectores AES-GCM con nombre, primer escritor configurado | Agregue lectores en todos los nodos, cambie el escritor, reescriba y retire claves antiguas tras caducar las copias. |

## Mantenimiento de seguridad e incidentes

A fecha de 2026-12-15, el plazo de seguridad de 0.x abarca desde la
publicación hasta la siguiente versión. Solo la última recibe correcciones.
Publique la versión sustituida y su fecha de fin en las notas de la nueva.
No hay fecha fija aprobada para producción. En una emergencia, aísle los
nodos, informe en privado según SECURITY.md, verifique sin conexión el
archivo corregido y su procedencia, pruébelo con datos restaurados y avance
nodo a nodo. Si se compromete una clave de firma, revóquela y distribuya una
raíz de reemplazo verificada de forma independiente antes de actualizar.
Recupere las claves de almacenamiento perdidas de la custodia separada,
pruebe el descifrado en una copia, rote y reescriba. Sin clave válida use
el último conjunto que pueda descifrarse.
