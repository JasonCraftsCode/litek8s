# Especificación 16n · Rutas de Pods y pasarelas WireGuard

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16a](16a-capacity-benchmarks.md), [16c](16c-namespace-isolation.md)

Las [pruebas de rutas](../spec16-qualification.md) reasignan 100 prefijos en el planificador y usan cuatro nodos ARM64 con tráfico HTTP bidireccional. La [prueba de concentradores fijos](../spec16-core.md) comprueba la selección del principal y del suplente, la retirada del prefijo sin recurrir a una ruta directa y la restauración de la malla por defecto. La detección de fallos puede interrumpir peticiones durante decenas de segundos. Quedan por probar los prefijos separados entre sedes.

## Elegir una topología

Separar la responsabilidad de las rutas del cifrado y la topología. La [malla por defecto](../networking.md) mantiene a todos los nodos como pares incluso cuando el tráfico usa un intermediario. Las [rutas externas de Pods](../cloud-controller-manager.md) ya desactivan esa red superpuesta. Una LAN privada sigue necesitando rutas hacia los CIDR de los Pods, como en el [ejemplo de kube-router](../kube-router.md).

Mantener el reenvío IP y el cifrado de WireGuard en el núcleo de Linux. En el perfil integrado, litek8s configura rutas y pares, comprueba la conectividad y aplica las políticas del host. Permitir que un enrutador externo o un CNI gestione las rutas avanzadas entre sedes. Una [pasarela de aplicaciones](16i-egress.md) compartida puede gestionar solicitudes HTTP, gRPC, MCP y de modelos de lenguaje con independencia de las rutas de los Pods. Delegar los túneles públicos a [proveedores de entrada](16o-cloud-ingress.md).

| Entorno | Opción propuesta para el operador |
| --- | --- |
| Clúster pequeño o nodos detrás de NAT | Conservar la malla WireGuard directa y el reenvío de respaldo. Ajustar las sondas y los mensajes de mantenimiento junto con la detección de conectividad. |
| LAN de confianza con enrutamiento | Permitir elegir explícitamente rutas directas sin túneles. Reutilizar rutas externas u ofrecer un gestor ligero de rutas para nodos de la misma subred. Verificar la conectividad bidireccional entre Pods antes de admitir tráfico. |
| Hub central | Configurar en cada extremo solo sus concentradores como pares. Enviar los prefijos autorizados por el concentrador activo. Probar la conmutación de rutas al de reserva. |
| Varias sedes | Enrutar localmente dentro de cada sede y cifrar el tráfico entre las pasarelas WireGuard designadas. Anunciar solo prefijos aprobados sin solapamientos. Usar una pasarela de reserva en las sedes que requieran conmutación por fallo. |

Tratar las pasarelas entre sedes como nodos de reenvío de confianza. Habilitar por separado el acceso VPN de clientes remotos y la salida a Internet. Nunca deducir la confianza de una dirección privada ni recurrir a tráfico sin cifrar si falla un túnel. Conservar las direcciones de origen y NetworkPolicy en cada salto. Rechazar las cargas aisladas cuando falte validar la aplicación de las políticas.

Para migrar, inventariar las rutas actuales, comprobar solapamientos de prefijos, rutas de retorno y MTU, y seguir el procedimiento existente de drenaje y reincorporación al cambiar el responsable de las rutas. Probar DNS, Services, tráfico permitido y denegado entre Pods, pérdida de pasarela y reversión. Comparar el número de pares, tráfico en reposo, latencia y rendimiento de las pasarelas con la malla completa. Medir la [CPU y memoria de los procesos de litek8s](16a-capacity-benchmarks.md) dedicadas al seguimiento y sondeo de pares por separado del reenvío en el núcleo, los clientes de túneles y los enrutadores externos. Verificar que al ceder la gestión de las rutas cesen los sondeos de la malla integrada.

Implementar un plan de rutas consultable por nodo. Mostrar primero el responsable actual, el número de pares y las rutas activas. Añadir después rutas LAN directas, un perfil con concentrador y el enrutamiento híbrido entre sedes. Asignar un solo responsable por prefijo. Rechazar solapamientos ambiguos y comprobar ambos sentidos antes del cambio. Conservar el plan anterior para revertir tras drenar.

**Prueba final.** El número de pares de un extremo debe permanecer acotado al añadir sedes. Probar cortes de enlaces, reinicio de pasarela, caducidad de acceso de clientes y pérdida del nodo de salida. Comprobar que las cargas aisladas no obtengan salida alternativa. Medir el salto adicional y la capacidad de la pasarela más ocupada.

## Código y pruebas

[`src/kube/agent/overlay.rs`](../../../src/kube/agent/overlay.rs) · [`src/kube/agent/relay.rs`](../../../src/kube/agent/relay.rs) · [`src/kube/join.rs`](../../../src/kube/join.rs) · [`bench/nat-e2e.sh`](../../../bench/nat-e2e.sh)
