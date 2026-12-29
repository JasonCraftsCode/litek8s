# Escucha privada de inventario

[English](README.md) · [Plan del sitio](../deploy/README.es.md)

Usa la [versión 1.8.1 de Agentgateway](https://github.com/agentgateway/agentgateway/releases/tag/v1.8.1) de tu arquitectura Linux. Empaqueta el binario estático verificado como punto de entrada de la imagen. Desde `extensions/actors`, usa el [Dockerfile de la pasarela](Dockerfile) con un directorio limpio que contenga únicamente el binario verificado llamado `agentgateway`.

```sh
docker build --platform "linux/$ARCH" -f gateway/Dockerfile -t "agentgateway:1.8.1-$ARCH" "$CONTEXT"
```

Asigna a `gatewayImage` en los [ajustes del sitio](../deploy/site.example.json) la referencia del registro con el digest OCI aprobado. Verifica la suma del ejecutable por separado. El [servidor nativo del sitio](../site-server/README.es.md) reenvía el flujo TCP del puente protegido a un Pod local listo de `agentgateway.actors-system.svc:9443`. TLS termina en ese Pod. Conserva la dirección del puente del Job y emite el certificado `listener.pem` para esa IP.

Crea el Secret `actors-agentgateway-tls` en `actors-system` con `listener.pem`, `listener.key`, la cadena y clave del cliente dedicado `agentgateway.pem` y `agentgateway.key`, `signer-ca.pem` para el servicio de entrada del coordinador y las claves públicas `cluster-jwks.json`. Mantén la clave opcional de continuación MCP, las credenciales del proveedor y los tokens de la API de Kubernetes fuera de este Pod. Su política de red admite TCP entrante por 9443 desde la dirección del puente y salidas de DNS y TCP por 19444 hacia el coordinador.

Desde `extensions/actors`, valida la configuración con una copia privada de los archivos del Secret en `$KEYS`. Usa el binario verificado y un SHA-256 de confianza obtenido de forma independiente. Asigna a `existingBridge` la configuración `startupConfig` ya confirmada antes de la validación.

```sh
umask 077
python3 -B gateway/configure.py --site "$SITE" --keys "$KEYS" --binary "$GATEWAY" --sha256 "$SHA256" > "$PRIVATE/listener.json"
python3 -IB deploy/render.py trusted-http "$SITE" > "$PRIVATE/execution.json"
```

El comando comprueba la versión, la revisión y el resumen del ejecutable y ejecuta `--validate-only`. El resultado utiliza el montaje de instalación en `/etc/actors/tls`. El generador incluye la misma configuración en el ConfigMap `actors-agentgateway`. Despliega la lista revisada. El Pod arranca con `-f /etc/actors/config.json`.

El proxy comprueba el token del Job, sustituye las cabeceras no fiables y reenvía el token verificado y el JSON por mTLS a `actors-gateway.actors-system.svc:19444`. Usa el [bridge.json del coordinador](../deploy/README.es.md) para fijar únicamente `service/agentgateway`. El coordinador vuelve a verificar el token y la asignación vigente antes de pasar al conector un valor tipado vinculado a la solicitud. Rechaza tokens sin los atributos del Job exigidos.

La [prueba local](../tests/common/agentgateway.rs) usa credenciales temporales y una asignación sintética. Ejecútala desde la raíz del repositorio con el binario verificado de la versión correspondiente.

```sh
ACTORS_AGENTGATEWAY="$GATEWAY" dev/cargo test --release --locked \
  --manifest-path extensions/actors/Cargo.toml --features agentgateway-trial \
  --test connector agentgateway::real_gateway_to_private_inventory -- --exact
```

Comprueba que haya pasado una prueba. Se verifican el proxy y los saltos TLS. El sitio aún necesita pruebas vigentes del host, la admisión, la proyección y el bloqueo de accesos directos. Retira la ruta y detén los trabajadores antes de cambiar credenciales. Rota por separado la confianza del coordinador y de la pasarela y repite las pruebas de rechazo.

## Ejecución MCP privada opcional

Añade `"executionMcp": true` a los ajustes del sitio y vuelve a generar los dos Pods juntos. El generador habilita la misma ruta en Agentgateway y en el coordinador. Conserva la identidad, la ubicación, las claves públicas y los requisitos de revisión de HTTP. Envía un token proyectado y JSON por `POST /v1alpha1/mcp` con `Accept: application/json, text/event-stream`. Se rechazan orígenes de navegador y cabeceras de sesión. El coordinador comprueba el Job vigente antes del descubrimiento y del envío y solo ofrece `inventory_action` para la ejecución revisada. Los argumentos deben coincidir con el resumen de la propuesta aprobada.

- Con `MCP-Protocol-Version: 2025-06-18`, inicializa, enumera las herramientas y envía la propuesta. Si la escritura queda pendiente, tras la revisión independiente repite la propuesta con el `operationId` recibido.
- Con [Streamable HTTP de 2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http), usa el [descubrimiento sin sesión](https://modelcontextprotocol.io/specification/2026-07-28/server/discover) y la versión, método, nombre de herramienta y metadatos correspondientes. Tras `input_required`, sigue el [protocolo de varias rondas](https://modelcontextprotocol.io/specification/2026-07-28/basic/patterns/mrtr). Espera la revisión independiente, usa otro ID JSON-RPC, conserva los argumentos y devuelve el valor opaco `params.requestState`. El estado firmado caduca en cinco minutos o antes si vence el Job o la operación. No confiere autoridad. Si caduca, repite el descubrimiento y usa la clave de solicitud original.

La pasarela reenvía las solicitudes HTTP al coordinador sin traducir MCP. Ninguno de los perfiles anuncia tareas MCP ni OAuth. La [prueba del binario original](../tests/common/agentgateway.rs) usa Jobs separados para comprobar repeticiones, cantidades alteradas, estado falsificado, degradación de versión, retirada de claves, pérdida de pertenencia entre rondas, cancelación y recuperación por HTTP. Verifica una sola emisión en caso de éxito y cero tras la revocación.

## Comparar los dos procesos de entrada de forma aislada

El [servidor directo en Rust](../tests/common/direct_gateway.rs) solo existe en el binario de pruebas de integración opcionales. El despliegue, el generador de configuración y los comandos instalados siguen requiriendo Agentgateway. La comparación crea identidades temporales de prueba y dos puertos de bucle local para el servidor de entrada y el firmante. Nunca lee la configuración de un clúster. Inicia un único proceso de entrada por sitio desechable y lo destruye antes de crear el siguiente sitio. Estos servicios locales prueban el protocolo de forma aislada. El coordinador instalado pasa valores privados de Rust al conector. Las pruebas locales con firmas que siguen cubren solo el protocolo de red. No uses sus tiempos para estimar el coste del coordinador instalado.

Desde la raíz del repositorio, asigna a `ACTORS_AGENTGATEWAY` la ruta del ejecutable verificado y ejecuta

```sh
export ACTORS_AGENTGATEWAY
dev/cargo test --release --locked --manifest-path extensions/actors/Cargo.toml \
  --features agentgateway-trial --test connector \
  agentgateway::compare_gateway_routes -- --exact --nocapture
```

Exige una prueba superada y el registro `ACTORS_GATEWAY_COMPARISON`. El mismo [controlador](../tests/common/agentgateway.rs) comprueba ambos servidores. Cada uno acepta TLS 1.3 y el token proyectado en dos rutas POST exactas. El firmante privado verifica la carga de trabajo vigente y emite una declaración de corta duración vinculada a la solicitud. El conector comprueba la declaración antes de registrar el envío y entregarlo al inventario. Las dos pruebas rechazan una segunda audiencia, un Pod o una ruta incorrectos, la identidad y el estado falsificados, las claves retiradas, la pérdida de pertenencia a grupos, los intentos obsoletos y el acceso directo al firmante y al conector. El caso satisfactorio exige un único envío, tres unidades liquidadas y un único cargo de 42 microunidades. La revocación debe dejar cero envíos y cero gasto.

La prueba de rechazo limita HTTP a 12 solicitudes con una reposición por minuto. La prueba de carga sintética normal admite 64 y repone 32 por segundo. MCP utiliza siempre estos últimos límites. Solo se aprovisionan las credenciales TLS y las claves públicas de las cargas de trabajo en el directorio del servidor de entrada. La clave de firma y la identidad de cliente del conector permanecen con el firmante.

### Comprobar rechazos y sustitución de claves

Con el mismo ejecutable verificado en `ACTORS_AGENTGATEWAY`, ejecuta la [prueba independiente de rechazo](../tests/common/gateway_denials.rs) desde la raíz del repositorio.

```sh
dev/cargo test --release --locked --manifest-path extensions/actors/Cargo.toml \
  --features agentgateway-trial --test connector \
  agentgateway::compare_gateway_denials -- --exact --nocapture
```

Exige una prueba superada y el registro `ACTORS_GATEWAY_DENIALS`. Cada servidor debe rechazar las mismas 21 proyecciones inválidas en **cada** protocolo, entre ellas una audiencia adicional, un UID de Job obsoleto, otra ServiceAccount u otro Pod, un vínculo con un Secret, una clave desconocida y un token caducado. Las cabeceras de identidad inyectadas no pueden autenticar ni modificar la propuesta. El Job carece de certificado de cliente. Ni él ni otro cliente registrado pueden acceder directamente al firmante, al conector o al inventario.

Cada sitio desechable acepta inicialmente dos claves públicas del clúster. El firmante privado retira la anterior mientras el servidor de entrada aún reconoce ambas. Por separado, el conector retira la clave de firma original antes de que el firmante reinicie con la nueva. La prueba detiene el servidor de entrada mientras una propuesta pendiente espera respuesta, comprueba la pérdida de conexión e inicia un único reemplazo con las claves públicas vigentes. Tras la cancelación el Job anterior pierde el descubrimiento de herramientas y el envío. Una declaración capturada que antes era válida no puede llegar al gestor de propuestas.

El coordinador de prueba acepta seis propuestas pendientes, con cero autorizaciones de envío y cero efectos en el proveedor. Se aplican los límites de tráfico normales durante toda la prueba. Los resultados solo cubren la interfaz local. No acreditan el cumplimiento en un nodo real, la protección frente a la repetición de un token de portador vigente ni el permiso para desplegar el servidor de comparación.

### Mediciones locales

La [ejecución guardada de macOS arm64](comparison-macos-arm64.json) usó macOS 27.3.1 y una compilación optimizada del binario de pruebas con Rust 1.99. La tabla recoge las medianas de tres pares de pruebas con orden alterno. Cada prueba usó un proceso y un sitio nuevos. Otros dos sitios comprobaron la retirada de pertenencia al grupo. Los tiempos incluyen el transporte de bucle local, la comprobación vigente de identidad y autorización, la transacción del diario y la respuesta. La finalización por MCP incluye además la escritura en el inventario y el recibo. Estas mediciones históricas solo cubren el tráfico de entrada.

| Entrada | RSS antes / después (KiB) | Disponibilidad (ms) | HTTP pendiente (ms) | Finalización aprobada por MCP (ms) |
| --- | ---: | ---: | ---: | ---: |
| Agentgateway 1.8.1 | 29 120 / 34 672 | 4,064 | 8,650 | 13,682 |
| Prueba directa en Rust | 10 128 / 14 432 | 4,115 | 7,421 | 12,961 |

La primera muestra de memoria se toma 120 ms después de abrir el socket. La última se toma tras la cancelación y la limitación de solicitudes. La mediana del tiempo de CPU del proceso de entrada fue de 0,04 segundos entre muestras en ambos perfiles. El tiempo de inicio del JSON incluye la generación de la configuración y la validación del binario de Agentgateway. El firmante y el resto del sitio se ejecutan fuera de los procesos medidos. Linux también registra PSS mediante `smaps_rollup`. macOS solo registra RSS. Estas pruebas breves no demuestran el cumplimiento de los objetivos de cinco minutos en reposo ni de rendimiento sostenido, y no autorizan ningún despliegue.
