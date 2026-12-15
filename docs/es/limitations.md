# Limitaciones

Lista honesta; hay más en [skills/litek8s/references/differences.md](../../skills/litek8s/references/differences.md).

- **Autenticación y RBAC.** Los servidores y los clusters de desarrollo
  nuevos usan HTTPS y RBAC por defecto. Los certificados de administración
  duran siete días. La API admite configuración estructurada de JWT, los
  flags tradicionales de OIDC, tokens estáticos y webhooks de revisión de
  tokens. La autorización HTTP de Node y NodeRestriction cubren parte de las
  reglas de Kubernetes. Revocar un certificado impide nuevas peticiones,
  aunque los watches y los flujos ya establecidos pueden continuar.
  La rotación de la CA de clientes y el [mTLS entre pares de Raft](ha.md#credenciales-entre-pares-de-raft-integrado)
  requieren un despliegue por etapas. Para reenviar la identidad a una API
  agregada hay que verificar el TLS del backend. [Autenticación y RBAC](auth.md)
- API Priority and Fairness asigna una plaza por petición limitada en
  ejecución, presta plazas disponibles y distribuye las peticiones entre
  subconjuntos aleatorios de colas. Consulta la [política y compatibilidad de APF](api-priority-and-fairness.md).
- Las API, los flags y los formatos en disco pueden cambiar entre versiones
  0.x sin migración.
- No todo el comportamiento del kubelet: los eventos de probes fallidas dicen
  qué se revisó, no la salida de la probe; los límites de costo de CEL
  de las reglas de CRDs no se aplican en ejecución (sí la estimación al crearlas).
- Las NetworkPolicies se aplican igual en nodos con crun y con Docker; un
  Docker cuyo host no puede filtrar el tráfico del bridge (sin `br_netfilter`,
  un Docker rootless sin un helper privilegiado en la red del host) no deja
  arrancar los pods aislados. El tráfico de un nodo hacia sus propios pods
  (probes, relays de NodePort y LoadBalancer, que corren en el nodo o, con
  Docker, dentro del pod) siempre se permite, y los pods con `NET_ADMIN`
  pueden falsificar direcciones de origen en el bridge de su nodo
  ([networking.md](networking.md#networkpolicies)).
- Una imagen descargada con los `imagePullSecrets` de un pod queda luego en el
  nodo para todos los pods, como con el default del kubelet (sin
  `KubeletEnsureSecretPulledImages`). Activa los [permisos de imagen por carga](registries.md#autorizar-imágenes-de-pods) en cada nodo para restringir la caché.
- `docker push` envía la única plataforma que guarda un tag (sin índices), y
  una imagen descargada cuyos blobs originales ya no se alcanzan se sube con
  otro ID de imagen ([docker.md](docker.md#subir-imágenes)).
- Las métricas cubren contenedores, nodos y estado del cluster; los endpoints
  `/metrics` de las aplicaciones no se recolectan (apunta un Prometheus a ellos).
- La VM de macOS nunca le devuelve a macOS la memoria que ya tocó (un límite de
  Virtualization.framework); en cambio, litek8s mantiene el guest pequeño
  ([dev.md](dev.md#memoria-en-macos)).
- Los servidores macOS usan Docker para los pods y están pensados para
  desarrollo; corre servidores y nodos reales en Linux.
