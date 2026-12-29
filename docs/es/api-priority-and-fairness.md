# Prioridad y equidad de la API

El servidor de la API carga los `flowcontrol.apiserver.k8s.io/v1` FlowSchemas y las PriorityLevelConfigurations del almacén de objetos.  Al iniciar un cluster, crea los objetos predeterminados de Kubernetes v1.33.13. Cada solicitud utiliza el primer FlowSchema que coincida, según el orden de precedencia establecido con `matchingPrecedence`. Las reglas de sujeto utilizan la identidad autenticada o la identidad impersonada. Una regla de recurso con `clusterScope: true` puede coincidir con una solicitud a nivel de cluster o una solicitud de colección en todos los namespaces. Para coincidir con un subrecurso, utilice el nombre completo, como `pods/status` o el comodín `*`. Si se encuentra una referencia a un nivel de prioridad ausente o inutilizable, se omite.

```sh
kubectl get flowschemas --sort-by=.spec.matchingPrecedence
kubectl get prioritylevelconfigurations
kubectl get --raw /metrics | grep '^litek8s_apf_'
```

Gestiona las políticas personalizadas con `kubectl apply`. Cada servidor
aplica los cambios de forma independiente desde su almacén local, Raft o
etcd. Cada nueva solicitud usa la política presente en ese almacén.
Los cambios en la cuota, `lendablePercent` o `borrowingLimitPercent`
actualizan los límites y conservan las solicitudes pendientes. Cambiar la
respuesta al alcanzar el límite o la configuración de colas, reemplazar
la política o eliminar el nivel de prioridad rechaza sus solicitudes
pendientes. Las que ya empezaron conservan sus plazas hasta terminar.
Los cambios de FlowSchema afectan a nuevas admisiones. Si faltan los
objetos `exempt` o `catch-all`, se usan valores predeterminados en memoria.
Sus especificaciones fijas garantizan el acceso de recuperación y una
política de último recurso.

El controlador actualiza la condición `Dangling` de cada FlowSchema cuando
cambia la referencia o su nivel de prioridad. El valor `True` indica que
el nivel almacenado falta o no se puede usar. Las políticas de recuperación
en memoria siguen disponibles si faltan sus objetos almacenados.

## Plazas y sobrecarga

Cada servidor parte de 64 plazas y redondea hacia arriba la cuota nominal
de cada nivel. La suma de las cuotas determina la capacidad efectiva.
Cada solicitud limitada ocupa una plaza desde que se despacha hasta que
termina el manejador. Un watch nativo ocupa una plaza mientras prepara y
encola la instantánea inicial o reproduce los eventos. La libera cuando
comienza el flujo en vivo. Exec, attach, port-forward, los logs de pods y
los flujos de proxy omiten la admisión. La política `exempt` predeterminada
cubre `system:masters` y las sondas.

Cada nivel reserva su cuota nominal menos las plazas que puede prestar.
`lendablePercent` indica la fracción que puede prestar. Se redondea a la
plaza más cercana y, en caso de empate, hacia arriba. Un nivel limitado
puede usar plazas compartidas libres por encima de su cuota, hasta un
máximo adicional de `nominal seats × borrowingLimitPercent / 100` con el
mismo redondeo. Un cero explícito impide superar la cuota. Si se omite el
límite, puede usar cualquier plaza compartida disponible. Al liberarse
plazas, tienen preferencia los niveles aptos en espera que aún no han
alcanzado su cuota. Si disminuye la capacidad, las solicitudes en curso
conservan sus plazas y los nuevos despachos respetan los límites actualizados.

Las políticas predeterminadas para nodos, elección de líder y controladores
conservan sus plazas protegidas aunque las listas y los watches ordinarios
tomen plazas prestadas. Los controladores integrados y los latidos de los
agentes escriben directamente en el almacén. La incorporación y la conexión
de agentes mantienen su autenticación y omiten APF. Estas rutas comparten
el runtime de la API, la CPU y el almacenamiento con las peticiones admitidas.

Un nivel `Reject` devuelve HTTP 429 si todas sus plazas están ocupadas.
Un nivel `Queue` usa el nombre del FlowSchema y el criterio `ByUser` o
`ByNamespace` para elegir un subconjunto de colas mediante shuffle sharding.
Añade la petición a la cola más corta del subconjunto. Alterna entre las
colas activas y mantiene el orden FIFO dentro de cada una. La espera está
limitada por la longitud configurada de la cola, 1.024 solicitudes pendientes
por nivel, 4.096 por servidor o el plazo de espera de la solicitud. Los
rechazos devuelven HTTP 429 y `Retry-After: 1`. APF encola las solicitudes
antes de leer el cuerpo HTTP, elimina las canceladas y crea las colas a
medida que se necesitan.

En `/metrics`, APF informa de las plazas nominales, las solicitudes activas
y en espera, los bytes asignados a entradas de cola y los motivos de rechazo.
El indicador de bytes cubre los espacios reservados en los búferes de las
colas. Las cabeceras, conexiones, canales de un solo uso y búferes de
respuesta o watch tienen costes independientes. Cuando están disponibles,
las respuestas incluyen los UID correspondientes en
`X-Kubernetes-PF-FlowSchema-UID` y `X-Kubernetes-PF-PriorityLevel-UID`.
Para medir cargas limitadas, usa una identidad sin privilegios.

Consulta `apiserver_flowcontrol_nominal_limit_seats` con la etiqueta
`priority_level` para ver las plazas nominales de cada nivel configurado.
Al eliminar un nivel, su muestra desaparece aunque aún queden solicitudes
en ejecución. La métrica `litek8s_apf_nominal_seats` sigue disponible
para los niveles limitados.

## Diferencias con Kubernetes v1.33.13

- litek8s usa una plaza por solicitud limitada en ejecución y redistribuye
  las plazas prestables libres al terminar solicitudes o cambiar la
  configuración. Kubernetes estima el trabajo de las listas y la
  propagación de escrituras a watches activos. Ajusta los límites de forma
  periódica según la demanda muestreada y suavizada. litek8s no contabiliza
  las solicitudes exentas. Solo la fracción prestable de su reserva nominal
  se suma al fondo común.
- La selección de colas usa shuffle sharding de Kubernetes. litek8s rota
  entre colas y asigna una plaza por solicitud. Kubernetes usa tiempo de
  servicio virtual y estimaciones de trabajo. Una solicitud ordinaria puede
  esperar una cuarta parte de su plazo desde la recepción. Los watches
  pueden esperar diez segundos. El intervalo de reintento es fijo.
- Los objetos predeterminados se guardan al arrancar y al asumir el liderazgo
  en HA. Quedan fuera la reconciliación continua de sus especificaciones,
  los endpoints de depuración de APF y el conjunto completo de métricas de
  Kubernetes.
- APF actúa después de autenticar y autorizar. La barrera de lectura de
  autenticación de etcd, las RPC internas y los endpoints de imágenes e
  informes de máquinas de litek8s quedan fuera de la cola. En HA, cada
  servidor HTTP por el que pasa una escritura reenviada aplica la admisión.
  Un watch agregado libera su plaza al delegarse. Las solicitudes agregadas
  ordinarias conservan la plaza hasta la respuesta del backend y comparten
  el plazo de la solicitud.
- Los límites se aplican a la inicialización del watch. Las conexiones
  abiertas y los búferes de respuesta mantienen su coste habitual.

[Kubernetes flowcontrol v1 tipos](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/api/flowcontrol/v1/types.go)
[Controlador APF de Kubernetes](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/util/flowcontrol/apf_controller.go)
[Filtro de solicitud de Kubernetes](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/server/filters/priority-and-fairness.go) ·
[Reglas de coincidencia de Kubernetes](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/util/flowcontrol/rule.go)
[Políticas predeterminadas de Kubernetes](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/apis/flowcontrol/bootstrap/default.go)

## Comparación de saturación por pares

Usa clusters desechables con la misma CPU y memoria. La prueba crea el
namespace `apf-bench`, un nivel de prioridad y un FlowSchema. Los clientes
que generan saturación y el cliente de control usan subconjuntos de colas
disjuntos. Los primeros saturan LIST y la inicialización de watches.
El cliente de control lista los mismos objetos. Otros clientes renuevan
un Lease de cinco segundos y modifican un ConfigMap como
`system:kube-controller-manager`. La prueba registra los estados, el p99
global y el de solicitudes exitosas, el rendimiento, el intervalo máximo
entre renovaciones correctas del Lease, la profundidad de la cola y la RSS
del servidor de API. litek8s también informa de los bytes de las entradas
de cola.

Haz al menos tres pruebas por pares alternando el orden y ejecutando el
cliente fuera de la VM del servidor de API. Con las políticas iniciales
estándar y las 600 plazas predeterminadas de Kubernetes, los valores de
`--shares` del ejemplo asignan tres plazas nominales al nivel de prueba.
Comprueba las plazas declaradas antes de comparar la latencia y la equidad.

```sh
bench/spec12-apf.py --target litek8s --kubeconfig "$LITEK8S_KUBECONFIG" --shares 9 > litek8s-apf.json
bench/spec12-apf.py --target upstream --kubeconfig "$UPSTREAM_KUBECONFIG" --shares 1 > upstream-apf.json
bench/spec12-apf.py --target base --kubeconfig "$BASE_KUBECONFIG" --shares 9 > base-apf.json
```

Usa [`bench/spec12-upstream.sh`](../../bench/spec12-upstream.sh) para
Kubernetes v1.33.13 y [`bench/spec12-cluster.sh`](../../bench/spec12-cluster.sh)
para litek8s. La prueba usa un kubeconfig de administración con el
certificado de cliente o token integrado y genera tráfico mediante
suplantación de identidad. Al finalizar elimina el namespace y la política.
Comprueba que haya sobrecarga en los flujos saturados, avance en el flujo
de control, menos de cinco segundos entre renovaciones del Lease y
escrituras correctas del controlador. Para las comparaciones sin saturación
entre la base y el candidato usa [`bench/perf-compare.sh`](../../bench/perf-compare.sh).
