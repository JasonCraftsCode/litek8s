# Escucha privada de inventario

[English](README.md) · [Plan del sitio](../deploy/README.es.md)

Usa la [versión 1.8.1 de Agentgateway](https://github.com/agentgateway/agentgateway/releases/tag/v1.8.1) con la [configuración independiente](https://agentgateway.dev/docs/standalone/latest/reference/configuration/). El generador comprueba el resumen del binario, la versión y la revisión y pide al binario que valide la configuración. Separa esta escucha de las rutas ordinarias. El operador debe conciliar cualquier escucha existente. No sobrescribas configuraciones ajenas.

Tras confirmar el plan de arranque del puente y la ubicación inmutable, monta un directorio privado con el certificado y la clave de la IP del puente (`listener.pem`, `listener.key`), la cadena y la clave de cliente dedicadas (`agentgateway.pem`, `agentgateway.key`), `signer-ca.pem` y las claves públicas del clúster en `cluster-jwks.json`. Mantén la clave de firma y la identidad de cliente del conector fuera de ese directorio. Restringe las claves a la cuenta del servicio. Desde la raíz del paquete, con un binario verificado y un resumen SHA-256 de confianza independiente, ejecuta

```sh
umask 077
python3 -B gateway/configure.py --site "$SITE" --keys "$KEYS" --binary "$GATEWAY" --sha256 "$SHA256" > "$PRIVATE/listener.json"
"$GATEWAY" -f "$PRIVATE/listener.json"
```

Ejecuta el comando `bridge` por separado con el `signerConfig` generado. Su transporte exige `purpose: "bridge"`, la dirección local `127.0.0.1:19444`, esa única autoridad en `allowedHosts`, ningún origen y un solo cliente fijado con el rol `gateway` y el sujeto `service/agentgateway`. Emite su certificado de servidor para `localhost`. Separa los puertos del proxy y del firmante. Autentica el conector por separado. La carga envía un token proyectado y una solicitud JSON normal. El proxy sustituye las cabeceras y reenvía el token solo al firmante mediante mTLS. El firmante comprueba de nuevo la proyección con las claves actuales y la asignación vigente. El conector recibe únicamente una afirmación de corta duración vinculada a la solicitud. Los tokens normales de Kubernetes sin los atributos del Job se rechazan. Desactiva la ruta si el clúster no puede proporcionarlos.

La [prueba local](../tests/common/agentgateway.rs) fija los resúmenes para Linux x86_64 y macOS arm64. Usa credenciales temporales y una asignación sintética. Ejecútala con el binario de la versión correspondiente

```sh
ACTORS_AGENTGATEWAY="$GATEWAY" cargo test --locked --features agentgateway-trial --test connector agentgateway::real_gateway_to_private_inventory -- --exact
```

Comprueba que haya pasado una prueba. Se verifican el proxy y los saltos TLS. El sitio aún necesita pruebas vigentes del host, la admisión, la proyección y el bloqueo de accesos directos. Retira la ruta y detén los trabajadores antes de cambiar credenciales. Rota por separado la confianza del firmante y de la pasarela y repite las pruebas de rechazo.

## Ejecución MCP privada opcional

Activa `--execution-mcp` en el generador y `"executionMcp": true` en la configuración del firmante. Conserva el inquilino, la ubicación del Job, las claves JWKS del clúster, el conector y la revisión de HTTP. Envía el token proyectado y JSON mediante `POST /v1alpha1/mcp` con `Accept: application/json, text/event-stream`. Esta ruta rechaza orígenes de navegador y cabeceras de sesión. El firmante comprueba el Job vigente antes del descubrimiento y de nuevo al enviar. Solo ofrece `inventory_action` para la acción elegida en la ejecución revisada. Los argumentos deben coincidir con el resumen de la propuesta aprobada.

- Con `MCP-Protocol-Version: 2025-06-18`, inicializa, enumera las herramientas y envía la propuesta. Si la escritura queda pendiente, tras la revisión independiente repite la propuesta con el `operationId` recibido.
- Con [Streamable HTTP de 2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http), usa el [descubrimiento sin sesión](https://modelcontextprotocol.io/specification/2026-07-28/server/discover) y la versión, método, nombre de herramienta y metadatos correspondientes. Tras `input_required`, sigue el [protocolo de varias rondas](https://modelcontextprotocol.io/specification/2026-07-28/basic/patterns/mrtr). Espera la revisión independiente, usa otro ID JSON-RPC, conserva los argumentos y devuelve el valor opaco `params.requestState`. El estado firmado caduca en cinco minutos o antes si vence el Job o la operación. No confiere autoridad. Si caduca, repite el descubrimiento y usa la clave de solicitud original.

La pasarela reenvía las solicitudes HTTP al firmante sin traducir MCP. Ninguno de los perfiles anuncia tareas MCP ni OAuth. La [prueba del binario original](../tests/common/agentgateway.rs) usa Jobs separados para comprobar repeticiones, cantidades alteradas, estado falsificado, degradación de versión, retirada de claves, pérdida de pertenencia entre rondas, cancelación y recuperación por HTTP. Verifica una sola emisión en caso de éxito y cero tras la revocación.

## Comparar los dos procesos de entrada de forma aislada

El [servidor directo en Rust](../tests/common/direct_gateway.rs) solo existe en el binario de pruebas de integración opcionales. El despliegue, el generador de configuración y los comandos instalados siguen requiriendo Agentgateway. La comparación crea identidades temporales de prueba y dos puertos de bucle local para el servidor de entrada y el firmante. Nunca lee la configuración de un clúster. Inicia un único proceso de entrada por sitio desechable y lo destruye antes de crear el siguiente sitio.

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

La [ejecución guardada de macOS arm64](comparison-macos-arm64.json) usó macOS 27.3.1 y una compilación optimizada del binario de pruebas con Rust 1.99. La tabla recoge las medianas de tres pares de pruebas con orden alterno. Cada prueba usó un proceso y un sitio nuevos. Otros dos sitios comprobaron la retirada de pertenencia al grupo. Los tiempos incluyen el transporte de bucle local, la comprobación vigente de identidad y autorización, la transacción del diario y la respuesta. La finalización por MCP incluye además la escritura en el inventario y el recibo.

| Entrada | RSS antes / después (KiB) | Disponibilidad (ms) | HTTP pendiente (ms) | Finalización aprobada por MCP (ms) |
| --- | ---: | ---: | ---: | ---: |
| Agentgateway 1.8.1 | 29 120 / 34 672 | 4,064 | 8,650 | 13,682 |
| Prueba directa en Rust | 10 128 / 14 432 | 4,115 | 7,421 | 12,961 |

La primera muestra de memoria se toma 120 ms después de abrir el socket. La última se toma tras la cancelación y la limitación de solicitudes. La mediana del tiempo de CPU del proceso de entrada fue de 0,04 segundos entre muestras en ambos perfiles. El tiempo de inicio del JSON incluye la generación de la configuración y la validación del binario de Agentgateway. El firmante y el resto del sitio se ejecutan fuera de los procesos medidos. Linux también registra PSS mediante `smaps_rollup`. macOS solo registra RSS. Estas pruebas breves no demuestran el cumplimiento de los objetivos de cinco minutos en reposo ni de rendimiento sostenido, y no autorizan ningún despliegue.
