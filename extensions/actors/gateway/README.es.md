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
