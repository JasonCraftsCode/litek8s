# Especificación 16i · Identidad de cargas, salida y DNS

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16c](16c-namespace-isolation.md)

Un [Job OCI de confianza](../agents.md) puede solicitar una ruta restringida autorizada. Su identidad proyectada incluye la ejecución, el intento y el UID del Job. El proxy comprueba el propietario y la autorización del namespace en cada solicitud.

## Primera ruta e identidad

Empezar con un Pod de servidor ordinario y un proveedor simulado. Vincular una credencial temporal a ServiceAccount, UID del Pod, audiencia y, para agentes, intento de ejecución. Derivar la identidad de atributos verificados y la asignación activa. Distinguir al solicitante de la carga. Reutilizar [certificados de Pods](09-pod-certificates.md) cuando corresponda. Denegar nuevas concesiones si no se puede verificar la identidad.

## Control en el host y pasarela

**Hoy.** La [salida restringida](../networking.md#experimento-de-salida-restringida) admite un proxy fijo o un Agentgateway compartido que el operador instala en el puente local. Los [Jobs de confianza](../agents.md) usan audiencias distintas para cada modo. Las [pruebas ARM64](../spec16-core.md) cubren HTTP, MCP, chat, el bloqueo del acceso directo, la cancelación de flujos y la retirada del entorno al revocar el permiso. El cierre de la conexión no permite determinar si el proveedor completó una acción externa. La salida de VM sin confianza sigue desactivada.

**Ruta propuesta.** Enviar el tráfico autorizado directamente desde el Pod a una instancia compartida de [Agentgateway](https://agentgateway.dev/docs/standalone/latest/) desplegada de forma independiente. Usarla para herramientas MCP, API HTTP y gRPC y solicitudes a modelos de lenguaje. Mantener el proxy integrado para comparaciones. Evitar un proxy por Pod y un segundo paso por el servidor de la API.

La [protección actual](../../../src/kube/agent/netpol.rs) bloquea destinos concretos. No obliga a que todo el tráfico público pase por una pasarela. Las [NetworkPolicies son aditivas](https://kubernetes.io/docs/concepts/services-networking/network-policies/). Ninguna política permisiva debe ampliar los límites del administrador.

- En la interfaz de cada entorno aislado en el host, permitir conexiones salientes nuevas solo a pasarelas autenticadas y a un resolvedor restringido. Instalar las reglas antes de iniciar el primer proceso. Vincular la identidad de origen al entorno, comprobar las rutas traducidas de Service e invalidar conexiones al revocar permisos. Rechazar modos de red incompatibles. Conservar las reglas durante reinicios y detener las cargas afectadas si se pierde la protección. Aplicar esto a cargas seleccionadas. La descarga de imágenes del nodo, el tráfico de control y las conexiones de la pasarela hacia los proveedores requieren reglas independientes.
- Dar al SDK la URL de la pasarela y una identidad breve con audiencia específica. Autorizar destino, método, modelo o herramienta según el espacio de nombres, ServiceAccount y ejecución verificados. Eliminar las credenciales del solicitante e inyectar la [autenticación del proveedor](https://agentgateway.dev/docs/standalone/latest/documentation/configuration/security/backend-authn/) solo en la conexión autorizada. Verificar redirecciones y direcciones resueltas. Los túneles TLS opacos impiden inyectar cabeceras HTTP o inspeccionar solicitudes. Denegar protocolos incompatibles por defecto.
- Limitar solicitudes, tokens y concurrencia en la pasarela. Los [límites locales](https://agentgateway.dev/docs/standalone/latest/documentation/configuration/resiliency/rate-limits/) se multiplican con las réplicas. Usar contabilidad compartida para un presupuesto estricto de toda la flota. Registrar identidad, ruta, decisión, latencia, consumo e identificador de solicitud. Omitir cuerpos, credenciales y parámetros sensibles por defecto. Cuando las [comprobaciones del despliegue](16m-app-observability.md) usen métricas de la pasarela, exigir que se atribuyan de forma fiable a la revisión que atiende las solicitudes.
- Conservar el [DNS del clúster](../../../src/kube/dns.rs) como autoridad. Hoy reenvía nombres externos. Ofrecer a los Pods restringidos solo registros autorizados de Pods y Services, sin recursión arbitraria. La pasarela resolverá los destinos externos. Limitar las cachés positivas y negativas por tamaño y TTL, separar las entradas por política e invalidarlas ante cambios. Probar DNS en el proceso de la pasarela solo si la implementación lo permite y resulta más barato que reutilizar el resolvedor actual.

Mantener el DNS del clúster independiente ante caídas de la pasarela. Validar un protocolo y destino cada vez, incluidas API de servidores comunes. Antes de retirar la pasarela, detener o trasladar las cargas que dependan de ella. Conservar las restricciones del host hasta validar el sustituto.

**Prueba de aceptación.** El proveedor simulado recibe la credencial inyectada y esta queda fuera del Job y sus registros. Se deniega una segunda identidad y el agotamiento del presupuesto devuelve 429. Probar IP directa, DNS alternativo, IPv6, UDP, metadatos, NodePort, tráfico entre nodos y políticas permisivas. Detener la pasarela, rotar claves, revocar acceso durante un flujo y reiniciar el agente. Ningún fallo debe abrir una salida directa. Verificar que una aplicación independiente y el DNS del clúster sigan funcionando. Comparar la CPU y la memoria de litek8s con las del mismo Job ordinario y medir aparte la pasarela compartida según [16a](16a-capacity-benchmarks.md).

## Código y pruebas

[`src/kube/agent/podcert.rs`](../../../src/kube/agent/podcert.rs) · [`src/kube/dns.rs`](../../../src/kube/dns.rs) · [`src/kube/agent/netpol.rs`](../../../src/kube/agent/netpol.rs)
