# Especificación 16o · Controladores de nube y entrada

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16c](16c-namespace-isolation.md), [16k](16k-service-lifecycle.md)

La [prueba de origen privado](../spec16-qualification.md) resuelve un Service por DNS del clúster, actualiza dos réplicas con tráfico HTTP, mantiene un flujo abierto, rechaza un host sin autorización y conserva el estado de otra clase de LoadBalancer. El generador escribe un fragmento de rutas para cloudflared. La reconciliación del DNS público y de los túneles sigue siendo externa.

## Responsabilidad de los controladores

Aprovechar las [opciones de propiedad actuales](../cloud-controller-manager.md) para la inicialización de nodos, las rutas y los LoadBalancers sin clase. Asignar un único responsable por recurso y función. Permitir otras [clases de LoadBalancer](https://kubernetes.io/docs/concepts/services-networking/service/) y GatewayClasses simultáneamente. En nubes mixtas exigir selección de nodos sin solapamientos admitida por cada controlador o un distribuidor que sea el único escritor. Rechazar conflictos. Validar un segundo proveedor junto a la prueba de Hetzner, incluidas concesiones de liderazgo, estado, finalizadores, caída del proveedor y eliminación.

Primero validar la configuración frente al inventario de proveedores y mostrar responsabilidades por Node, ruta y UID del Service. Reservar concesiones y finalizadores distintos por proveedor. Usar identificadores de recursos del proveedor para reconciliar de forma idempotente. Probar la transferencia solo tras la renuncia del responsable anterior. Mantener el valor predeterminado sin clase en instalaciones sin cambios.

## Prueba con Cloudflare

Para entrada HTTP sencilla, traducir las rutas y hosts aprobados a [reglas de entrada de cloudflared](https://developers.cloudflare.com/tunnel/features/locally-managed-tunnels/configuration-file/) dirigidas al DNS del Service, con un 404 final. El cliente del túnel resuelve las rutas en su propio proceso. Reservar las credenciales de gestión de DNS, túneles y grupos de destinos para un controlador opcional separado. Rechazar conflictos de nombres y reglas incompatibles. Usar una implementación de Gateway API para políticas más complejas.

Distribuir conectores entre nodos, comprobar la disponibilidad real del origen y actualizar uno a la vez. La disponibilidad de los destinos del Service gobierna las actualizaciones ordinarias. Para distribuir tráfico por peso entre versiones o conmutar entre sedes, usar [identificadores de túnel distintos y grupos de Cloudflare](https://developers.cloudflare.com/cloudflare-one/networks/connectors/cloudflare-tunnel/routing-to-tunnel/public-load-balancers/). Las réplicas de un identificador forman un único destino del balanceador. Verificar reversión, flujos activos, eliminación de rutas y reconciliación tras una caída del proveedor.

**Prueba final.** Actualizar dos réplicas con tráfico HTTP y flujos continuos y rechazar después una ruta errónea. Exigir que siga activa la última ruta válida. Verificar que el segundo proveedor conserve su estado y recursos. Retirar solo registros propios del controlador tras trasladar el tráfico. Publicar los pasos de limpieza manual de cada proveedor si han caducado las credenciales.

## Código y pruebas

[`src/integrations.rs`](../../../src/integrations.rs) · [`src/kube/service.rs`](../../../src/kube/service.rs) · [`compat/fixtures/spec12/hetzner-ccm/check-local.py`](../../../compat/fixtures/spec12/hetzner-ccm/check-local.py)
