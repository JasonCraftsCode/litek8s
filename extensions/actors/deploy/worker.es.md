# Crear una imagen de trabajo para un sitio

[English](worker.md) · [Despliegue del sitio](README.es.md) · [Inscripción para revisión](review.es.md)

La imagen reutilizable fija la dirección de la pasarela, su conjunto de CA públicas y un adaptador. El ejecutor solo pasa el ID del intento, el plazo y la dirección de la pasarela. Prepara un contexto de compilación nuevo fuera del repositorio con estos tres archivos comunes.

- `litek8s-actors` es la versión de lanzamiento verificada para Linux musl y la arquitectura del nodo. Usa el [perfil de actores](README.es.md) de esa arquitectura.
- `gateway-ca.pem` contiene las CA públicas del servicio TLS. Su certificado debe incluir la IP del puente entre los SAN.
- `worker.json` debe coincidir exactamente con la modalidad elegida. Cambia la dirección de ejemplo por el destino IPv4 privado inscrito.

| Modalidad | Configuración de ejemplo | Archivos adicionales |
| --- | --- | --- |
| `inventory` | `{"bridge":"10.42.0.1:9443"}` | Ninguno |
| `rig` | `{"bridge":"10.42.0.1:9443","harness":"rig@1"}` | Binario estático `actors-rig-worker` compilado como se indica abajo |
| `goose-managed` | `{"bridge":"10.42.0.1:9443","harness":"goose-managed@1"}` | `actors-goose-worker` estático según la [guía de habilidades](skills.es.md) |
| `pi` | `{"bridge":"10.42.0.1:9443","harness":"pi@1"}` | Versión de lanzamiento de Node 24 como `node` e instalación autónoma de Pi 1.12.0 como `sdk/` |

Para Rig 0.47.2, ejecuta estos comandos desde la raíz del repositorio en un sistema Linux de la arquitectura elegida. El espacio de trabajo independiente usa los mismos parámetros de optimización y generación de código que el actor. Antes de crear la imagen, comprueba el binario y el archivo de bloqueo de dependencias con los de la compilación aprobada.

```sh
manifest=extensions/actors/src/harness/rig/Cargo.toml
target=$(dev/cargo --print-target)
dev/cargo build --locked --release --manifest-path "$manifest"
worker="${CARGO_TARGET_DIR:-extensions/actors/src/harness/rig/target}/$target/release/actors-rig-worker"
sha256sum "$worker"
install -m 0555 "$worker" "$RIG_CONTEXT/actors-rig-worker"
```

Para Pi, comprueba el [inventario de Node y el SDK](../PILOT.es.md) sobre los artefactos de destino. El árbol del SDK debe incluir las dependencias de ejecución y permitir la lectura al UID 65532. Excluye enlaces simbólicos y lanzadores del gestor de paquetes. Usa una imagen `PI_RUNTIME` fijada por resumen con solo el cargador dinámico y las bibliotecas compartidas necesarias. Excluye archivos del proyecto, credenciales, claves privadas, instaladores y estado de usuario.

Compila solo la modalidad elegida en su propio contexto. Los ejemplos usan un sistema de compilación de la arquitectura de destino.

```sh
recipe=extensions/actors/deploy/worker.Dockerfile
docker build -f "$recipe" --target inventory -t worker-inventory "$INVENTORY_CONTEXT"
docker build -f "$recipe" --target rig -t worker-rig "$RIG_CONTEXT"
docker build -f "$recipe" --target pi --build-arg PI_RUNTIME="$PI_RUNTIME" -t worker-pi "$PI_CONTEXT"
```

Inscribe el resumen de la imagen en `placement.image` y en la configuración de revisión correspondiente. Drena los Jobs antes de cambiarla. Nunca cambies de adaptador durante un intento activo. El trabajador de inventario obtiene la propuesta aprobada después de la verificación. Las imágenes anteriores con una `proposal` fija aún requieren esa entrada exacta.

## Límites de ejecución

Usa la [plantilla de Job de confianza](../src/runner/template.rs) con raíz de solo lectura, un volumen emptyDir nuevo en `/workspace` y una credencial proyectada de corta duración para la pasarela. El proceso hijo del SDK usa canales privados de entrada y salida. Linux debe aplicar Landlock ABI 3 o posterior y permitir el filtro seccomp adicional. El lanzador restringe el acceso a los archivos de ejecución y al directorio nuevo e impide crear sockets. Pi recibe un archivo de modelos privado y usa una sesión en memoria. Todos los SDK deben comprobar que no pueden escuchar en la interfaz local antes de recibir el plan. El Job se detiene si falla el aislamiento o cambia la revisión.

El cliente se autentica mediante TLS 1.3 en cada llamada. Comprueba el intento, el plazo, el resumen del catálogo de revisión 19, los esquemas y el descubrimiento MCP. Verifica los alias nativos del SDK en cada turno. El coordinador mantiene el historial, las credenciales del modelo, la contabilidad de uso y el espacio de trabajo. Autoriza cada llamada de forma independiente. Una revisión admite hasta ocho turnos. Un parche sigue siendo privado y la solicitud de una prueba requiere una revisión separada. No se ofrecen copias del repositorio, terminales ni compilaciones nativas. La CLI original de Goose permanece desactivada. [Goose gestionado](skills.es.md) puede ofrecer `load_skill` para un conjunto de nombres aprobado explícitamente.

## Probar el entorno instalado

En una máquina virtual Linux desechable, instala los archivos de una imagen en sus rutas absolutas con un directorio `/workspace` vacío y escribible. Configura el puente de ejemplo con un puerto libre de la interfaz IPv4 privada aislada de la máquina. Proporciona un certificado de servidor temporal con la IP entre sus SAN, su clave y la CA pública correspondiente en `/etc/actors/gateway-ca.pem`. Usa exactamente `a.fake.sig` sin salto de línea en `/var/run/litek8s/egress/token`. Ejecuta la prueba sin privilegios. La clave del servidor de prueba debe permanecer fuera de la imagen y de los directorios del SDK.

```sh
python3 -IB tests/site/worker_sdk.py --binary /litek8s-actors --cert "$CERT" --key "$KEY"
```

La [prueba](../tests/site/worker_sdk.py) verifica 13 mensajes para Rig o Pi que abarcan dos lecturas, una propuesta de parche, una solicitud de prueba y un resultado final. Otro proceso recibe una denegación en el sexto mensaje y debe detenerse. Goose gestionado añade una llamada de habilidad y alcanza 15 mensajes. Con un catálogo vacío se intercambian cinco mensajes. Las [pruebas de Goose](../../../bench/results/2026-12-28-spec17-connected/goose-sdk.jsonl) pasaron en ARM64. Cada ejecución debe dejar vacío el directorio temporal. Rig y Pi superaron la prueba en Ubuntu 24.04 para ARM64 con Linux 6.8 en una máquina virtual. La prueba usa una pasarela TLS sintética. Verifica por separado el Pod, Agentgateway, la admisión, los límites de recursos, el tráfico saliente y la limpieza en el sitio de destino.
